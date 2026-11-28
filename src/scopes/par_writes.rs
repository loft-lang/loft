// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! PAR worker writes: whether a `par` worker writes state its parent owns, directly or through
//! the functions it calls (`@FR-C-Shared`, `@FR-C-Impure`, @C93).

use crate::data::{Data, Definition, ImpureCategory, Purity, Type, Value};
use crate::fxhash::FxHashSet as HashSet;

/// Deep parent-write check for `par()` workers (`@FR-C-Shared`, @C93).
///
/// Recurses through user-fn callees (carrying a bitmask of which callee parameters alias
/// starter-owned state) until it finds a write (`OpSet*` or `Purity::Impure(ParentWrite)`)
/// whose target aliases a tainted parameter.  Returns `"worker → helper → bad_callee"` or
/// `"worker writes captured `x`"` when found, and `None` when every write hits worker-owned
/// local state or a hidden return buffer.
#[must_use]
pub fn worker_calls_parent_write_deep(data: &Data, worker_d_nr: u32) -> Option<String> {
    if worker_d_nr == u32::MAX || (worker_d_nr as usize) >= data.definitions.len() {
        return None;
    }
    let def = &data.definitions[worker_d_nr as usize];
    let write_taint = visible_param_bits(def, 0);
    // Root parameter 0 is an element of the `par` source collection, where `@C116` (`loft#247`
    // and `#318`) already prohibits capturing closures and structs carrying them; standalone
    // structs passed in extra slots `1..n` have no collection gate and may hold a closure.
    let closure_taint = visible_param_bits(def, 1);
    let mut visited = HashSet::default();
    let worker_name = def.name.strip_prefix("n_").unwrap_or(&def.name).to_string();
    walk_deep_parent_write(
        &def.code,
        data,
        worker_d_nr,
        (write_taint, closure_taint),
        &mut visited,
    )
    .map(|chain| {
        if chain == worker_name {
            chain
        } else {
            format!("{worker_name}{chain}")
        }
    })
}

/// Bitmask with bit `i.min(63)` set for every non-hidden attribute `i` (skipping the first
/// `skip_visible` visible attributes) of `def` that can carry starter-owned store state
/// (`param_can_alias_store`, excluding root `Type::Function` parameters because
/// `parse_parallel_worker_fn` admits only non-capturing functions with no closure record;
/// `u64::MAX` when `def` declares no attributes yet, e.g. synthetic unit-test definitions whose
/// argument slots live only in `def.variables`).
fn visible_param_bits(def: &Definition, skip_visible: usize) -> u64 {
    if def.attributes.is_empty() {
        return u64::MAX;
    }
    let mut mask = 0u64;
    let mut vis_idx = 0usize;
    for (i, a) in def.attributes.iter().enumerate() {
        if a.hidden || a.name.starts_with("__") {
            continue;
        }
        let include = vis_idx >= skip_visible;
        vis_idx += 1;
        if include
            && param_can_alias_store(&a.typedef)
            && !matches!(a.typedef.base(), Type::Function(..))
        {
            mask |= 1u64 << i.min(63);
        }
    }
    mask
}

/// Whether parameter `attr_idx` can share a heap/reference store (`@FR-F-ParamHeap`,
/// `@FR-F-ParamRef`).  Plain scalar parameters copy by value (`@FR-F-ParamScalar`), so an
/// expression reading a tainted field into a scalar argument (`helper(b, e.x)`) never aliases the
/// starter's store inside `helper`.
fn param_can_alias_store(tp: &Type) -> bool {
    !matches!(
        tp.base(),
        Type::Integer(_)
            | Type::Float
            | Type::Single
            | Type::Boolean
            | Type::Character
            | Type::Enum(_, false, _)
            | Type::Void
    )
}

/// Find a parent-state write reachable from `value`, following calls into user fns with the
/// bitmask of `current_fn`'s tainted parameters.
///
/// PRODUCTION-WIRED — `parse_parallel` turns `Some` into the @C93 `Level::Error` that refuses
/// the program — so the fallback arm descends via `for_each_child` so no unlisted `Value`
/// wrapper can hide a write.
fn walk_deep_parent_write(
    value: &Value,
    data: &Data,
    current_fn: u32,
    taint: (u64, u64),
    visited: &mut HashSet<(u32, u64, u64)>,
) -> Option<String> {
    let (write_taint, closure_taint) = taint;
    match value {
        Value::Call(callee, args) => {
            if let Some(var) = raw_write_to_captured(*callee, args, current_fn, data, write_taint) {
                return Some(format!(" writes captured `{var}`"));
            }
            if let Some(chain) =
                call_deep_parent_write(*callee, args, data, current_fn, taint, visited)
            {
                return Some(chain);
            }
            for a in args {
                if let Some(chain) = walk_deep_parent_write(a, data, current_fn, taint, visited) {
                    return Some(chain);
                }
            }
            None
        }
        // `CallRef` target is unknown at compile time: if any argument aliases tainted parent
        // state, refuse conservatively because the runtime callee could mutate through it.
        Value::CallRef(target, args) => {
            if current_fn != u32::MAX && (current_fn as usize) < data.definitions.len() {
                let def = &data.definitions[current_fn as usize];
                let param_tps = if *target < def.variables.count()
                    && let Type::Function(ps, ..) = def.variables.tp(*target).base()
                {
                    Some(ps.as_slice())
                } else {
                    None
                };
                for (i, a) in args.iter().enumerate() {
                    let can_alias = param_tps
                        .and_then(|ps| ps.get(i))
                        .is_none_or(param_can_alias_store);
                    if can_alias && arg_may_alias_tainted(a, def, data, write_taint) {
                        return Some(" calls a function value with captured state".to_string());
                    }
                }
                if captured_param_viewed_by(def, *target, closure_taint).is_some() {
                    return Some(" calls a captured function value".to_string());
                }
            }
            for a in args {
                if let Some(chain) = walk_deep_parent_write(a, data, current_fn, taint, visited) {
                    return Some(chain);
                }
            }
            None
        }
        Value::Block(b) => {
            for v in &b.operators {
                if let Some(chain) = walk_deep_parent_write(v, data, current_fn, taint, visited) {
                    return Some(chain);
                }
            }
            None
        }
        Value::Insert(vs) => {
            for v in vs {
                if let Some(chain) = walk_deep_parent_write(v, data, current_fn, taint, visited) {
                    return Some(chain);
                }
            }
            None
        }
        Value::If(c, t, e) => walk_deep_parent_write(c, data, current_fn, taint, visited)
            .or_else(|| walk_deep_parent_write(t, data, current_fn, taint, visited))
            .or_else(|| walk_deep_parent_write(e, data, current_fn, taint, visited)),
        Value::Loop(body) => {
            for v in &body.operators {
                if let Some(chain) = walk_deep_parent_write(v, data, current_fn, taint, visited) {
                    return Some(chain);
                }
            }
            None
        }
        Value::Set(_, rhs) => walk_deep_parent_write(rhs, data, current_fn, taint, visited),
        Value::Span(b) => walk_deep_parent_write(&b.1, data, current_fn, taint, visited),
        other => {
            let mut found = None;
            other.for_each_child(&mut |c| {
                if found.is_none() {
                    found = walk_deep_parent_write(c, data, current_fn, taint, visited);
                }
            });
            found
        }
    }
}

/// True when the first argument of a `ParentWrite` op/builtin (`OpAppendVector`, `OpPushInt`,
/// `hash_set`, …) resolves to a worker-owned root variable (not viewing any tainted parameter in
/// `tainted_attrs`, or targeting a hidden return buffer).  Fallback `false` when `args[0]` has no
/// identifiable root: an unknown target can only REFUSE a write, never license one.
fn first_arg_is_untainted(
    args: &[Value],
    current_fn: u32,
    data: &Data,
    tainted_attrs: u64,
) -> bool {
    let Some(v) = args.first().and_then(|a| accessor_root_var(a, data)) else {
        return false;
    };
    if current_fn == u32::MAX || (current_fn as usize) >= data.definitions.len() {
        return false;
    }
    let def = &data.definitions[current_fn as usize];
    captured_param_viewed_by(def, v, tainted_attrs).is_none()
}

/// @PLN102 @C93 — walk an accessor chain (`OpGet*(base, …)` / `OpSlotTag` / `OpRefFromChildRec` /
/// `TupleGet` / `Var`, span-transparent) down to its root variable.  Fallback `None` means the
/// expression is not a direct projection from a single variable, which every caller treats
/// conservatively (`first_arg_is_untainted` answers `false`; `arg_may_alias_tainted` scans all
/// mentioned variables).
pub(super) fn accessor_root_var(v: &Value, data: &Data) -> Option<u16> {
    match v {
        Value::Var(n) | Value::TupleGet(n, _) => Some(*n),
        Value::Span(b) => accessor_root_var(&b.1, data),
        Value::Call(d, args) if (*d as usize) < data.definitions.len() => {
            let name = &data.definitions[*d as usize].name;
            if name.starts_with("OpGet") || name == "OpSlotTag" || name == "OpRefFromChildRec" {
                args.first().and_then(|a| accessor_root_var(a, data))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Conservative taint test for an argument `arg` passed from `def` to a callee parameter:
/// follows projections, `Block`/`Insert` tails (so a fresh struct literal `Insert([Database(r),
/// …, Var(r)])` reads `r`, which has empty deps and is untainted), and `If` branches; for any
/// other expression (such as a nested call returning a borrowed place), falls back to whether ANY
/// variable mentioned anywhere in `arg` views a tainted parameter — an over-approximation can
/// only REFUSE a write, never license one.
fn arg_may_alias_tainted(arg: &Value, def: &Definition, data: &Data, tainted_attrs: u64) -> bool {
    if tainted_attrs == 0 {
        return false;
    }
    if let Some(root) = accessor_root_var(arg, data) {
        return captured_param_viewed_by(def, root, tainted_attrs).is_some();
    }
    match arg {
        Value::Span(b) => arg_may_alias_tainted(&b.1, def, data, tainted_attrs),
        Value::Block(bl) => bl
            .operators
            .last()
            .is_some_and(|tail| arg_may_alias_tainted(tail, def, data, tainted_attrs)),
        Value::Insert(ops) => ops
            .last()
            .is_some_and(|tail| arg_may_alias_tainted(tail, def, data, tainted_attrs)),
        Value::If(_, t, f) => {
            arg_may_alias_tainted(t, def, data, tainted_attrs)
                || arg_may_alias_tainted(f, def, data, tainted_attrs)
        }
        other => other.any_node(&mut |n| match n {
            Value::Var(v) | Value::TupleGet(v, _) => {
                captured_param_viewed_by(def, *v, tainted_attrs).is_some()
            }
            _ => false,
        }),
    }
}

/// @PLN102 @C93 — is this call a RAW field/element write (`OpSet*`) whose accessor root views a
/// tainted parameter of `current_fn`?
fn raw_write_to_captured(
    callee: u32,
    args: &[Value],
    current_fn: u32,
    data: &Data,
    tainted_attrs: u64,
) -> Option<String> {
    if tainted_attrs == 0
        || (callee as usize) >= data.definitions.len()
        || !data.definitions[callee as usize].name.starts_with("OpSet")
    {
        return None;
    }
    let root = args.first().and_then(|a| accessor_root_var(a, data))?;
    if current_fn == u32::MAX || (current_fn as usize) >= data.definitions.len() {
        return None;
    }
    let def = &data.definitions[current_fn as usize];
    captured_param_viewed_by(def, root, tainted_attrs)
}

/// The tainted parameter `root` is, or VIEWS through its dep chain, naming it — `None` when the
/// chain reaches only untainted parameters, worker-local allocations, or a hidden return buffer.
fn captured_param_viewed_by(def: &Definition, root: u16, tainted_attrs: u64) -> Option<String> {
    if tainted_attrs == 0 {
        return None;
    }
    let mut stack = vec![root];
    let mut seen = HashSet::default();
    while let Some(v) = stack.pop() {
        if !seen.insert(v) || v >= def.variables.count() {
            continue;
        }
        if def.variables.is_argument(v) {
            let name = def.variables.name(v);
            if let Some((idx, a)) = def
                .attributes
                .iter()
                .enumerate()
                .find(|(_, a)| a.name == name)
            {
                if !a.hidden && (tainted_attrs & (1u64 << idx.min(63))) != 0 {
                    return Some(name.to_string());
                }
            } else if tainted_attrs != 0 {
                return Some(name.to_string());
            }
            continue;
        }
        stack.extend(def.variables.tp(v).depend());
    }
    None
}

fn call_deep_parent_write(
    callee: u32,
    args: &[Value],
    data: &Data,
    current_fn: u32,
    taint: (u64, u64),
    visited: &mut HashSet<(u32, u64, u64)>,
) -> Option<String> {
    let (write_taint, closure_taint) = taint;
    if callee == u32::MAX || (callee as usize) >= data.definitions.len() {
        return None;
    }
    let callee_def = &data.definitions[callee as usize];
    match callee_def.purity {
        Purity::Pure
        | Purity::Impure(
            ImpureCategory::HostIo
            | ImpureCategory::Prng
            | ImpureCategory::Io
            | ImpureCategory::ParCall,
        ) => None,
        Purity::Impure(ImpureCategory::ParentWrite) => {
            if first_arg_is_untainted(args, current_fn, data, write_taint) {
                None
            } else if callee_def.name.starts_with("Op")
                && current_fn != u32::MAX
                && let Some(root) = args.first().and_then(|a| accessor_root_var(a, data))
            {
                let name = data.definitions[current_fn as usize].variables.name(root);
                Some(format!(" writes captured `{name}`"))
            } else {
                Some(format!(
                    " → {}",
                    callee_def
                        .name
                        .strip_prefix("n_")
                        .unwrap_or(&callee_def.name)
                ))
            }
        }
        Purity::Unknown => {
            if matches!(callee_def.code, Value::Null) {
                None
            } else {
                let next_taint = if current_fn != u32::MAX
                    && (current_fn as usize) < data.definitions.len()
                    && !callee_def.attributes.is_empty()
                {
                    let from_def = &data.definitions[current_fn as usize];
                    let mut w_mask = 0u64;
                    let mut c_mask = 0u64;
                    for (i, attr) in callee_def.attributes.iter().enumerate() {
                        if !attr.hidden && param_can_alias_store(&attr.typedef) {
                            if args.get(i).is_some_and(|a| {
                                arg_may_alias_tainted(a, from_def, data, write_taint)
                            }) {
                                w_mask |= 1u64 << i.min(63);
                            }
                            if args.get(i).is_some_and(|a| {
                                arg_may_alias_tainted(a, from_def, data, closure_taint)
                            }) {
                                c_mask |= 1u64 << i.min(63);
                            }
                        }
                    }
                    (w_mask, c_mask)
                } else if args.is_empty() && callee_def.attributes.is_empty() {
                    // Synthetic test definitions without attributes inherit the caller's taint.
                    taint
                } else {
                    (0, 0)
                };
                if visited.insert((callee, next_taint.0, next_taint.1)) {
                    walk_deep_parent_write(&callee_def.code, data, callee, next_taint, visited).map(
                        |chain| {
                            format!(
                                " → {}{}",
                                callee_def
                                    .name
                                    .strip_prefix("n_")
                                    .unwrap_or(&callee_def.name),
                                chain
                            )
                        },
                    )
                } else {
                    None
                }
            }
        }
    }
}

#[cfg(test)]
mod par_deep_tests {
    use super::worker_calls_parent_write_deep;
    use crate::data::{Data, DefType, ImpureCategory, Purity, Type, Value};
    use crate::lexer::{Lexer, Position};

    fn pos() -> Position {
        Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        }
    }

    #[test]
    fn deep_parent_write_is_found_through_a_return() {
        let mut d = Data::new();
        let bad = d.add_def("vector_add", &pos(), DefType::Function);
        d.definitions[bad as usize].purity = Purity::Impure(ImpureCategory::ParentWrite);
        let worker = d.add_def("worker", &pos(), DefType::Function);
        d.definitions[worker as usize].code = Value::Return(Box::new(Value::Call(bad, vec![])));
        assert!(
            worker_calls_parent_write_deep(&d, worker).is_some(),
            "a parent write behind a `return` must still be reported"
        );
    }

    #[test]
    fn deep_walks_through_user_helper() {
        let mut d = Data::new();
        let bad = d.add_def("vector_add", &pos(), DefType::Function);
        d.definitions[bad as usize].purity = Purity::Impure(ImpureCategory::ParentWrite);
        let helper = d.add_def("helper", &pos(), DefType::Function);
        d.definitions[helper as usize].code = Value::Call(bad, vec![]);
        let worker = d.add_def("worker", &pos(), DefType::Function);
        d.definitions[worker as usize].code = Value::Call(helper, vec![]);
        let result = worker_calls_parent_write_deep(&d, worker);
        assert!(result.is_some());
        let chain = result.unwrap();
        assert!(chain.contains("worker"));
        assert!(chain.contains("helper"));
        assert!(chain.contains("vector_add"));
    }

    #[test]
    fn deep_skips_unannotated_native() {
        let mut d = Data::new();
        let op = d.add_def("OpAddInt", &pos(), DefType::Function);
        let worker = d.add_def("worker", &pos(), DefType::Function);
        d.definitions[worker as usize].code = Value::Call(op, vec![]);
        assert!(worker_calls_parent_write_deep(&d, worker).is_none());
    }

    #[test]
    fn deep_handles_recursive_user_fn() {
        let mut d = Data::new();
        let worker = d.add_def("worker", &pos(), DefType::Function);
        d.definitions[worker as usize].code = Value::Call(worker, vec![]);
        assert!(worker_calls_parent_write_deep(&d, worker).is_none());
    }

    #[test]
    fn deep_par_call_callee_is_safe() {
        let mut d = Data::new();
        let pf = d.add_def("parallel_queue", &pos(), DefType::Function);
        d.definitions[pf as usize].purity = Purity::Impure(ImpureCategory::ParCall);
        let worker = d.add_def("worker", &pos(), DefType::Function);
        d.definitions[worker as usize].code = Value::Call(pf, vec![]);
        assert!(worker_calls_parent_write_deep(&d, worker).is_none());
    }

    #[test]
    fn deep_local_arg_to_parent_write_is_safe() {
        let mut d = Data::new();
        let mut lex = Lexer::from_str("", "test");
        let bad = d.add_def("OpAppendVector", &pos(), DefType::Function);
        d.definitions[bad as usize].purity = Purity::Impure(ImpureCategory::ParentWrite);
        let worker = d.add_def("worker", &pos(), DefType::Function);
        let v = d.definitions[worker as usize].variables.add_variable(
            "local_v",
            &Type::Boolean,
            &mut lex,
        );
        d.definitions[worker as usize].code = Value::Call(bad, vec![Value::Var(v)]);
        assert!(worker_calls_parent_write_deep(&d, worker).is_none());
    }

    #[test]
    fn deep_mutating_helper_is_safe_on_worker_local_and_refused_on_worker_param() {
        let mut d = Data::new();
        let mut lex = Lexer::from_str("", "test");
        let box_def = d.add_def("Boxed", &pos(), DefType::Struct);
        let ref_tp = Type::Reference(box_def, crate::data::Deps::none());
        let set_op = d.add_def("OpSetInt", &pos(), DefType::Function);

        let helper = d.add_def("set_n", &pos(), DefType::Function);
        d.add_attribute(&mut lex, helper, "self", ref_tp.clone());
        let h_self = d.definitions[helper as usize]
            .variables
            .add_variable("self", &ref_tp, &mut lex);
        d.definitions[helper as usize]
            .variables
            .become_argument(h_self);
        d.definitions[helper as usize].code = Value::Call(
            set_op,
            vec![Value::Var(h_self), Value::Int(0), Value::Int(9)],
        );

        // Worker 1 calls helper(local_box): untainted -> None.
        let w_ok = d.add_def("w_local", &pos(), DefType::Function);
        d.add_attribute(&mut lex, w_ok, "e", ref_tp.clone());
        let w_ok_e = d.definitions[w_ok as usize]
            .variables
            .add_variable("e", &ref_tp, &mut lex);
        d.definitions[w_ok as usize]
            .variables
            .become_argument(w_ok_e);
        let w_ok_local = d.definitions[w_ok as usize]
            .variables
            .add_variable("b", &ref_tp, &mut lex);
        d.definitions[w_ok as usize].code = Value::Call(helper, vec![Value::Var(w_ok_local)]);
        assert!(worker_calls_parent_write_deep(&d, w_ok).is_none());

        // Worker 2 calls helper(e): tainted -> Some("w_param → set_n writes captured `self`").
        let w_bad = d.add_def("w_param", &pos(), DefType::Function);
        d.add_attribute(&mut lex, w_bad, "e", ref_tp.clone());
        let w_bad_e = d.definitions[w_bad as usize]
            .variables
            .add_variable("e", &ref_tp, &mut lex);
        d.definitions[w_bad as usize]
            .variables
            .become_argument(w_bad_e);
        d.definitions[w_bad as usize].code = Value::Call(helper, vec![Value::Var(w_bad_e)]);
        let got = worker_calls_parent_write_deep(&d, w_bad);
        assert_eq!(
            got.as_deref(),
            Some("w_param → set_n writes captured `self`")
        );
    }
}
