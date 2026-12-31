// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-B-Copy` — the `lost-write` lint's question of a callee: does it act on nothing but what
//! it is handed and the stores it makes?  A front-layer question (it asks `use_analysis` which
//! parameters a closure writes), so it lives beside the lint and not in `pure_reuse`, whose
//! operator tables it reads.

use crate::data::{Data, DefType, Value};
use crate::pure_reuse::{own_writes, reads_only, root};

/// Does user function `f` act on nothing but what it is handed and the stores it makes — a body
/// of read, arithmetic and write operators, pure natives and calls of such functions, with no
/// output, no closure call and no recursion?  The `lost-write` lint's question (`@FR-B-Copy`):
/// a call of one whose written parameters are all handed the copy lets nothing of the copy out,
/// so the copy's read inside it observes nothing.  A call of a closure the function built itself
/// counts when that closure is confined and writes nothing it was handed
/// (`local_closure_confined`).  A recursive, native or unknown callee answers no, so the lint
/// misses a lost write rather than reports one that is not.
pub(crate) fn effect_confined(
    data: &Data,
    f: u32,
    memo: &mut crate::fxhash::FxHashMap<u32, bool>,
    visiting: &mut Vec<u32>,
) -> bool {
    if let Some(&c) = memo.get(&f) {
        return c;
    }
    let def = data.def(f);
    let def_body = data.body(f);
    let def_body = data.body(f);
    if !matches!(def.def_type, DefType::Function)
        || matches!(def_body.code(), Value::Null)
        || visiting.contains(&f)
    {
        return false;
    }
    visiting.push(f);
    let mut ok = true;
    def_body.code().any_node(&mut |n| {
        match n {
            Value::Call(d, args) => {
                if (*d as usize) >= data.definitions.len() {
                    ok = false;
                } else {
                    let name = data.def(*d).name();
                    if matches!(name, "OpFreeRef" | "OpFreeRefIfDistinct") {
                        // Releasing a store a local of `f` holds (a closure's record, a
                        // temporary) reaches nothing outside `f`.
                        ok = args
                            .first()
                            .and_then(|a| root(a, data))
                            .is_some_and(|x| !def_body.variables.is_argument(x));
                    } else if name.starts_with("Op") || matches!(data.body(*d).code(), Value::Null) {
                        if !(reads_only(name) || crate::shared_call::pure_native(data, *d)) {
                            // A write lands in a store a variable of `f` holds: its own, or one
                            // it was handed.  Any other operator may reach the outside.
                            ok = own_writes(name).is_some_and(|ts| {
                                ts.iter()
                                    .flatten()
                                    .all(|&t| args.get(t).and_then(|a| root(a, data)).is_some())
                            });
                        }
                    } else {
                        ok = effect_confined(data, *d, memo, visiting);
                    }
                }
            }
            Value::CallRef(x, _) => ok = local_closure_confined(data, def_body, *x, memo, visiting),
            Value::Yield(_) | Value::Parallel(_) => ok = false,
            _ => {}
        }
        !ok
    });
    visiting.pop();
    memo.insert(f, ok);
    ok
}

/// Is a call through local `x` of `def` — a closure `def` built itself (`foot = fn(t) {…}`) —
/// confined to `def`'s own stores?  Every bind of `x` must make a closure (`FnRef`) whose function
/// is [`effect_confined`] and writes none of its parameters: not its closure record, so not
/// what it captured either, which a write through the record would reach unseen.  A parameter,
/// or a bind of anything else, answers no: such a callee could be any function.
fn local_closure_confined(
    data: &Data,
    def_body: &crate::data::Body,
    x: u16,
    memo: &mut crate::fxhash::FxHashMap<u32, bool>,
    visiting: &mut Vec<u32>,
) -> bool {
    if def_body.variables.is_argument(x) {
        return false;
    }
    let mut made: Vec<u32> = Vec::new();
    let mut other = false;
    def_body.code().walk(&mut |n| {
        if let Value::Set(to, rhs) = n
            && *to == x
            && !matches!(rhs.unspan(), Value::Null)
        {
            let mut found = None;
            rhs.walk(&mut |m| {
                if let Value::FnRef(d, _, _) = m {
                    found = u32::try_from(*d).ok();
                }
            });
            match found {
                Some(d) => made.push(d),
                None => other = true,
            }
        }
    });
    !other
        && !made.is_empty()
        && made.iter().all(|&d| {
            (d as usize) < data.definitions.len()
                && effect_confined(data, d, memo, visiting)
                && crate::use_analysis::callee_written_params(
                    data,
                    d,
                    &mut std::collections::HashMap::default(),
                    &mut Vec::new(),
                )
                .is_empty()
        })
}
