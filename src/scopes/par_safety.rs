// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Sub-rule purity: whether a pattern-matching sub-rule function has no observable side effects
//! and may be invoked speculatively and backtracked over.

use crate::data::{Data, DefType, ImpureCategory, Purity, Value};
use crate::fxhash::FxHashSet as HashSet;

/// @PLN35 PC4 — is a sub-rule PURE, hence safe to invoke speculatively and backtrack over?  A
/// sub-rule's effect must be UNOBSERVABLE, because a cursor `match` may invoke it even when the
/// arm is not taken (the call is hoisted unconditionally) and, once mixing lands, may backtrack
/// over it.  So the OBSERVABLE / non-deterministic / concurrent categories (host I/O, I/O, prng,
/// par-call) disqualify it; a `parent_write` does NOT (record construction + the cursor advance
/// ARE parent writes — internal and unavoidable), and an un-annotated native builtin is pure
/// (every observable builtin is annotated `#impure`), which admits a loop marker's check
/// (`__loop_check`, @C203: it fails only where the loop that ran made no progress) while
/// `assert` stays out.  Descends the call graph; a recursion cycle
/// is optimistically pure (it must consume through a base case — and PC3 already rejects
/// left-recursive sub-rules).  An indirect `CallRef` is conservatively impure (its target is not
/// statically known).
#[must_use]
pub fn sub_rule_is_pure(data: &Data, d_nr: u32) -> bool {
    data.trace_row_read(d_nr, "code", "sub_rule_is_pure");
    let mut visited = HashSet::default();
    walk_sub_rule_pure(data, d_nr, &mut visited)
}

fn walk_sub_rule_pure(data: &Data, d_nr: u32, visited: &mut HashSet<u32>) -> bool {
    if !visited.insert(d_nr) {
        return true; // cycle — break optimistically (PC3 rejects left recursion separately)
    }
    if d_nr == u32::MAX || (d_nr as usize) >= data.definitions.len() {
        return false;
    }
    let def = &data.definitions[d_nr as usize];
    let def_body = &data.bodies[d_nr as usize];
    if !matches!(def.def_type, DefType::Function) {
        return false;
    }
    match def.purity {
        Purity::Pure => true,
        Purity::Impure(
            ImpureCategory::HostIo
            | ImpureCategory::Io
            | ImpureCategory::Prng
            | ImpureCategory::ParCall,
        ) => false,
        Purity::Impure(ImpureCategory::ParentWrite) => true,
        Purity::Unknown => {
            // @PLN249 B10 — a callee placed from its header answers as its body did.
            if let Some(fact) = super::placed_fact(data, d_nr, super::FACT_SUB_RULE_PURE) {
                fact.is_some()
            } else if matches!(def_body.code, Value::Null) {
                true
            } else {
                !def_body.code.any_node(&mut |n| match n {
                    Value::Call(callee, _) => !walk_sub_rule_pure(data, *callee, visited),
                    Value::CallRef(_, _) => true,
                    _ => false,
                })
            }
        }
    }
}
