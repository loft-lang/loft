// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks
//! `@FR-R-QuietLog` — a log call whose message has no effect runs only when its record would be
//! written: `log_x(m, file, line)` becomes `if __log_on(severity, file) { log_x(m, file, line) }`,
//! so a record below the level is not formatted.  Decided in the IR phase for both backends.
//!
//! A message has no effect when it is a `Formatted string` block that sets only its own work
//! text and the buffers its calls answer into, and calls only QUIET callees: the operators that
//! cannot raise and write nothing else (the formatting and appending operators, reads,
//! comparisons, the arithmetic that does not divide, the widening conversions — and a division
//! or remainder only by a non-zero literal), and a function — the program's or the standard
//! library's — that sets only its own locals and the text buffers it answers into, applies only
//! those operators (so it claims no store: a helper answering a record is never quiet), has no
//! loop and no call through a reference, and calls only quiet callees: a least fixed point, so a
//! recursive function is never one.  A `#pure` declaration is not enough: it promises the value
//! is the only RESULT, and a fault the body reports (a division by zero) is not one.  Skipping
//! such a message is unobservable: it prints nothing, writes nothing anyone reads, reports no
//! fault and always finishes.  Any other message is evaluated as before, whatever the level.
//!
//! `LOFT_NO_QUIET_LOG=1` keeps every call as written.

use crate::data::{Data, DefType, Value};
use crate::fxhash::FxHashSet as HashSet;

fn off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_QUIET_LOG").is_ok_and(|v| v != "0"))
}

/// The operators a message may call: none raises and none writes past the message's own text.
const QUIET: [&str; 27] = [
    "OpFormat",
    "OpAppendText",
    "OpAppendStack",
    "OpCreateStack",
    "OpAppendCharacter",
    "OpGet",
    "OpLength",
    "OpSize",
    "OpEq",
    "OpNe",
    "OpLt",
    "OpLe",
    "OpGt",
    "OpGe",
    "OpAddInt",
    "OpAddLong",
    "OpAddFloat",
    "OpAddSingle",
    "OpMinInt",
    "OpMulInt",
    "OpMulLong",
    "OpMulFloat",
    "OpMulSingle",
    "OpNot",
    "OpConvTextFrom",
    "OpConvFloatFrom",
    "OpConvBoolFrom",
];

fn nonzero_literal(v: &Value) -> bool {
    match v.unspan() {
        Value::Int(k) => *k != 0,
        Value::Long(k) => *k != 0,
        Value::Float(k) => *k != 0.0,
        Value::Single(k) => *k != 0.0,
        _ => false,
    }
}

/// An operator a message, or a function it calls, may apply: one that cannot raise and writes
/// nothing past its own operand.
fn quiet_op(data: &Data, d: u32, args: &[Value]) -> bool {
    let name = data.def(d).name();
    if name.starts_with("OpDiv") || name.starts_with("OpRem") {
        args.get(1).is_some_and(nonzero_literal)
    } else {
        QUIET.iter().any(|q| name.starts_with(q))
    }
}

/// The callees a message may call, once a message calls one beyond the quiet operators.
struct Callees {
    quiet: Option<HashSet<u32>>,
}

impl Callees {
    fn quiet(&mut self, data: &Data, d: u32, args: &[Value]) -> bool {
        if (d as usize) >= data.definitions.len() {
            return false;
        }
        quiet_op(data, d, args)
            || self
                .quiet
                .get_or_insert_with(|| quiet_functions(data))
                .contains(&d)
    }
}

/// The functions a message may call: each writes only its own locals and the buffers it answers
/// into, never through a parameter, has no loop and no call through a reference, and calls only
/// quiet callees — the least fixed point, so a function joins once everything it calls is in,
/// and a recursive one never does.
fn quiet_functions(data: &Data) -> HashSet<u32> {
    let cands: Vec<u32> = (0..data.definitions())
        .filter(|&d| {
            let def = data.def(d);
            let def_body = data.body(d);
            def.def_type == DefType::Function && !matches!(def_body.code(), Value::Null)
        })
        .collect();
    crate::fixpoint::solve(&cands, crate::fixpoint::Fixpoint::Least, |f, quiet| {
        let def = data.def(f);
        let def_body = data.body(f);
        // The parameters a caller hands in; the hidden ones are buffers the call itself owns.
        let params: Vec<u16> = def
            .attributes()
            .iter()
            .filter(|a| !a.hidden)
            .map(|a| def_body.variables().var(a.var_name()))
            .collect();
        let own =
            |v: &Value| crate::pure_reuse::root(v, data).is_some_and(|r| !params.contains(&r));
        !def_body.code().any_node(&mut |n| match n {
            Value::Loop(_) | Value::CallRef(..) | Value::Yield(_) | Value::Parallel(_) => true,
            Value::Set(x, _) => params.contains(x),
            Value::Call(d, args) => {
                if (*d as usize) >= data.definitions.len() {
                    return true;
                }
                let callee = data.def(*d);
                let name = callee.name();
                let callable =
                    quiet_op(data, *d, args) || name.starts_with("OpFree") || quiet.contains(d);
                let target_own = crate::pure_reuse::text_write_target(name)
                    .is_none_or(|t| args.get(t).is_some_and(own));
                let buffers_own =
                    callee.attributes().iter().zip(args).all(|(a, v)| {
                        !a.hidden || buffer_var(v).is_some_and(|x| !params.contains(&x))
                    });
                !(callable && target_own && buffers_own)
            }
            _ => false,
        })
    })
}

/// The variable a call's return-buffer argument names: the variable, or the last value of the
/// block that makes it (`{ b = ""; OpCreateStack(b) }`).
fn buffer_var(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(x) => Some(*x),
        Value::Block(b) => b
            .operators
            .iter()
            .rev()
            .find(|o| !matches!(o, Value::Line(_)))
            .and_then(buffer_var),
        Value::Call(_, args) if args.len() == 1 => buffer_var(&args[0]),
        _ => None,
    }
}

/// Is `msg` a message without effect: a `Formatted string` block that sets only the work text it
/// answers and the buffers its calls answer into, and calls only quiet callees?
fn quiet(data: &Data, callees: &mut Callees, msg: &Value) -> bool {
    let Value::Block(b) = msg.unspan() else {
        return false;
    };
    if b.name != "Formatted string" {
        return false;
    }
    let Some(Value::Var(work)) = b
        .operators
        .iter()
        .rev()
        .find(|o| !matches!(o, Value::Line(_)))
        .map(Value::unspan)
    else {
        return false;
    };
    // The buffers the message's calls answer into: every hidden argument — a result buffer or
    // a text work buffer, each minted for this one call.
    let mut own = vec![*work];
    msg.any_node(&mut |n| {
        if let Value::Call(d, args) = n
            && (*d as usize) < data.definitions.len()
        {
            let hidden = data
                .def(*d)
                .attributes()
                .iter()
                .zip(args)
                .filter(|(a, _)| a.hidden);
            own.extend(hidden.filter_map(|(_, v)| buffer_var(v)));
        }
        false
    });
    !msg.any_node(&mut |n| match n {
        Value::Set(x, _) => !own.contains(x),
        Value::Call(d, args) => !callees.quiet(data, *d, args),
        Value::CallRef(..)
        | Value::Return(_)
        | Value::Yield(_)
        | Value::Parallel(_)
        | Value::TuplePut(..) => true,
        _ => false,
    })
}

/// What one function's rewrite reads: the log functions with their severities, the level test,
/// and the function's name for the census.
struct Site<'a> {
    logs: &'a [(u32, i32)],
    log_on: u32,
    fname: &'a str,
}

fn rewrite(data: &Data, site: &Site, callees: &mut Callees, v: &mut Value) -> usize {
    let mut n = 0;
    v.for_each_child_mut(&mut |c| n += rewrite(data, site, callees, c));
    let Value::Call(d, args) = v.unspan() else {
        return n;
    };
    let Some(&(_, sev)) = site.logs.iter().find(|(l, _)| l == d) else {
        return n;
    };
    if args.len() != 3 {
        return n;
    }
    if !quiet(data, callees, &args[0]) {
        crate::rewrite_census::declined_in(
            "R-QuietLog",
            site.fname,
            "log",
            "the message has an effect",
        );
        return n;
    }
    let test = Value::Call(site.log_on, vec![Value::Int(sev), args[1].clone()]);
    let call = std::mem::replace(v, Value::Null);
    *v = Value::If(Box::new(test), Box::new(call), Box::new(Value::Null));
    n + 1
}

/// `@FR-R-QuietLog` over every function: answers how many log calls now test the level first.
pub fn rewrite_program(data: &mut Data) -> usize {
    if off() {
        return 0;
    }
    let log_on = data.def_nr("n___log_on");
    if log_on == u32::MAX {
        return 0;
    }
    let logs: Vec<(u32, i32)> = ["n_log_info", "n_log_warn", "n_log_error", "n_log_fatal"]
        .iter()
        .zip(0..)
        .map(|(name, sev)| (data.def_nr(name), sev))
        .filter(|(d, _)| *d != u32::MAX)
        .collect();
    let mut total = 0;
    let mut callees = Callees { quiet: None };
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function || matches!(def_body.code(), Value::Null) {
            continue;
        }
        let calls = def_body
            .code()
            .any_node(&mut |n| matches!(n, Value::Call(c, _) if logs.iter().any(|(l, _)| l == c)));
        if !calls {
            continue;
        }
        let fname = def.name().to_string();
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let site = Site {
            logs: &logs,
            log_on,
            fname: &fname,
        };
        let n = rewrite(data, &site, &mut callees, &mut code);
        data.bodies[d as usize].code = code;
        if n > 0 {
            data.bodies[d as usize].variables.reset_intervals();
            crate::scopes::compute_function_intervals(data, d);
            crate::scopes::assign_function_slots(data, d);
            total += n;
        }
    }
    crate::rewrite_census::fired("R-QuietLog", total);
    total
}
