// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks
//! `@FR-R-QuietLog` — a log call whose message has no effect runs only when its record would be
//! written: `log_x(m, file, line)` becomes `if __log_on(severity, file) { log_x(m, file, line) }`,
//! so a record below the level is not formatted.  Decided in the IR phase for both backends.
//!
//! A message has no effect when it is a `Formatted string` block that sets only its own work
//! text and calls only operators that cannot raise and write nothing else: the formatting and
//! appending operators, reads, comparisons, the arithmetic that does not divide, the widening
//! conversions — and a division or remainder only by a non-zero literal.  Skipping such a
//! message is unobservable: it prints nothing, writes nothing anyone reads, and reports no
//! fault.  Any other message is evaluated as before, whatever the level.
//!
//! `LOFT_NO_QUIET_LOG=1` keeps every call as written.

use crate::data::{Data, DefType, Value};

fn off() -> bool {
    crate::env_once!(std::env::var("LOFT_NO_QUIET_LOG").is_ok_and(|v| v != "0"))
}

/// The operators a message may call: none raises and none writes past the message's own text.
const QUIET: [&str; 24] = [
    "OpFormat",
    "OpAppendText",
    "OpAppendCharacter",
    "OpGet",
    "OpLength",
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

/// Is `msg` a message without effect: a `Formatted string` block that sets only the work text it
/// answers and calls only quiet operators?
pub(crate) fn quiet(data: &Data, msg: &Value) -> bool {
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
    let work = *work;
    !msg.any_node(&mut |n| match n {
        Value::Set(x, _) => *x != work,
        Value::Call(d, args) => {
            let name = data.def(*d).name();
            if name.starts_with("OpDiv") || name.starts_with("OpRem") {
                !args.get(1).is_some_and(nonzero_literal)
            } else {
                !QUIET.iter().any(|q| name.starts_with(q))
            }
        }
        Value::CallRef(..)
        | Value::Return(_)
        | Value::Yield(_)
        | Value::Parallel(_)
        | Value::TuplePut(..) => true,
        _ => false,
    })
}

fn rewrite(data: &Data, logs: &[(u32, i32)], log_on: u32, v: &mut Value, fname: &str) -> usize {
    let mut n = 0;
    v.for_each_child_mut(&mut |c| n += rewrite(data, logs, log_on, c, fname));
    let Value::Call(d, args) = v.unspan() else {
        return n;
    };
    let Some(&(_, sev)) = logs.iter().find(|(l, _)| l == d) else {
        return n;
    };
    if args.len() != 3 {
        return n;
    }
    if !quiet(data, &args[0]) {
        crate::rewrite_census::declined_in("R-QuietLog", fname, "log", "the message has an effect");
        return n;
    }
    let test = Value::Call(log_on, vec![Value::Int(sev), args[1].clone()]);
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
    for d in 0..data.definitions() {
        let def = data.def(d);
        if def.def_type != DefType::Function || matches!(def.code(), Value::Null) {
            continue;
        }
        let calls = def
            .code()
            .any_node(&mut |n| matches!(n, Value::Call(c, _) if logs.iter().any(|(l, _)| l == c)));
        if !calls {
            continue;
        }
        let fname = def.name().to_string();
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        let n = rewrite(data, &logs, log_on, &mut code, &fname);
        data.definitions[d as usize].code = code;
        if n > 0 {
            data.definitions[d as usize].variables.reset_intervals();
            crate::scopes::compute_function_intervals(data, d);
            crate::scopes::assign_function_slots(data, d);
            total += n;
        }
    }
    crate::rewrite_census::fired("R-QuietLog", total);
    total
}
