// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! PAR worker writes: whether a `par` worker writes state its parent owns, directly or through
//! the functions it calls (`@FR-C-Shared`, `@FR-C-Impure`, @C93).

use crate::data::{Data, Definition, ImpureCategory, Purity, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};

type RefVarLinks = HashMap<u16, Vec<u16>>;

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
    // Root parameter 0 is an element of the `par` source collection, where `@C116` already
    // prohibits capturing closures and structs carrying them; standalone
    // structs passed in extra slots `1..n` have no collection gate and may hold a closure.
    let closure_taint = visible_param_bits(def, 1);
    let links = collect_refvar_links(def, data);
    let mut visited = HashSet::default();
    let worker_name = def.name.strip_prefix("n_").unwrap_or(&def.name).to_string();
    walk_deep_parent_write(
        &def.code,
        data,
        worker_d_nr,
        (write_taint, closure_taint),
        &links,
        &mut visited,
    )
    .map(|chain| {
        if worker_name.starts_with("__par_") {
            chain.strip_prefix(" → ").unwrap_or(&chain).to_string()
        } else if chain == worker_name {
            chain
        } else {
            format!("{worker_name}{chain}")
        }
    })
}

/// Map each local `Type::RefVar(_)` binding (`p = &bag.n`, `_plink_1 = slot_n(bag)`, …) in `def`
/// to the variables its link-install / repoint statements (`@FR-B-Ref-Intro`, `@FR-B-Ref-Repoint`)
/// point at, so scalar/text place links carry provenance even when the pointee type has no `Deps`.
fn collect_refvar_links(def: &Definition, data: &Data) -> RefVarLinks {
    let mut links: RefVarLinks = HashMap::default();
    def.code.walk(&mut |node| {
        // A slot cell (`cell = OpSlotTag(a.next)`, @PLN219) is handed to a `&` parameter as
        // `OpCreateStack(cell)`: it names the field of `a` the way a `&` link does.
        // A link to an out-of-line child (`cur = &a.next` with `next: L?`, the link word of
        // C18 5c) is bound as `OpRefFromChildRec(…)` into a local typed as the record, not
        // `&`: it names the child the way the slot cell does (P3-D36, `uncrossed/p12`).
        let slot_cell = |rhs: &Value| {
            matches!(rhs.unspan(), Value::Call(d, _)
            if (*d as usize) < data.definitions.len()
                && matches!(
                    data.definitions[*d as usize].name.as_str(),
                    "OpSlotTag" | "OpRefFromChildRec"
                ))
        };
        if let Value::Set(v, rhs) = node.unspan()
            && *v < def.variables.count()
            && ((matches!(def.variables.tp(*v).base(), Type::RefVar(_))
                && crate::scopes::link_set_repoints(data, &def.variables, *v, rhs))
                || slot_cell(rhs))
        {
            let entry = links.entry(*v).or_default();
            if let Some(root) = accessor_root_var(rhs, data) {
                if !entry.contains(&root) {
                    entry.push(root);
                }
            } else {
                rhs.walk(&mut |n| {
                    if let Value::Var(u) | Value::TupleGet(u, _) = n
                        && !entry.contains(u)
                    {
                        entry.push(*u);
                    }
                });
            }
        }
    });
    links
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
        if a.hidden || a.label().starts_with("__") {
            continue;
        }
        let include = vis_idx >= skip_visible;
        vis_idx += 1;
        if include
            && param_can_alias_store(&a.typedef)
            && !matches!(a.typedef.base(), Type::Function(..) | Type::RefVar(_))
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
    links: &RefVarLinks,
    visited: &mut HashSet<(u32, u64, u64)>,
) -> Option<String> {
    let (write_taint, _) = taint;
    match value {
        Value::Call(callee, args) => {
            if let Some(var) =
                raw_write_to_captured(*callee, args, current_fn, links, data, write_taint)
            {
                return Some(format!(" writes captured `{var}`"));
            }
            if let Some(chain) =
                call_deep_parent_write(*callee, args, data, current_fn, taint, links, visited)
            {
                return Some(chain);
            }
            for a in args {
                if let Some(chain) =
                    walk_deep_parent_write(a, data, current_fn, taint, links, visited)
                {
                    return Some(chain);
                }
            }
            None
        }
        // `CallRef` target is unknown at compile time: if any argument aliases tainted parent
        // state, refuse conservatively because the runtime callee could mutate through it.
        Value::CallRef(target, args) => {
            if let Some(reason) =
                callref_parent_write(*target, args, data, current_fn, taint, links)
            {
                return Some(reason);
            }
            for a in args {
                if let Some(chain) =
                    walk_deep_parent_write(a, data, current_fn, taint, links, visited)
                {
                    return Some(chain);
                }
            }
            None
        }
        Value::Block(b) => {
            for v in &b.operators {
                if let Some(chain) =
                    walk_deep_parent_write(v, data, current_fn, taint, links, visited)
                {
                    return Some(chain);
                }
            }
            None
        }
        Value::Insert(vs) => {
            for v in vs {
                if let Some(chain) =
                    walk_deep_parent_write(v, data, current_fn, taint, links, visited)
                {
                    return Some(chain);
                }
            }
            None
        }
        Value::If(c, t, e) => walk_deep_parent_write(c, data, current_fn, taint, links, visited)
            .or_else(|| walk_deep_parent_write(t, data, current_fn, taint, links, visited))
            .or_else(|| walk_deep_parent_write(e, data, current_fn, taint, links, visited)),
        Value::Loop(body) => {
            for v in &body.operators {
                if let Some(chain) =
                    walk_deep_parent_write(v, data, current_fn, taint, links, visited)
                {
                    return Some(chain);
                }
            }
            None
        }
        Value::Set(v, rhs) => {
            // `@FR-B-Ref-Write` — a `Set` on a `&T` parameter or local link that does NOT
            // re-point the link writes through the place it names.
            if write_taint != 0
                && current_fn != u32::MAX
                && (current_fn as usize) < data.definitions.len()
            {
                let def = &data.definitions[current_fn as usize];
                if *v < def.variables.count()
                    && matches!(def.variables.tp(*v).base(), Type::RefVar(_))
                    && !crate::scopes::link_set_repoints(data, &def.variables, *v, rhs)
                    && let Some(var) = captured_param_viewed_by(def, links, *v, write_taint)
                {
                    return Some(format!(" writes captured `{var}`"));
                }
            }
            walk_deep_parent_write(rhs, data, current_fn, taint, links, visited)
        }
        Value::Span(b) => walk_deep_parent_write(&b.1, data, current_fn, taint, links, visited),
        // P17-R1: a written capture is a link.  A closure BUILT here whose lambda writes a
        // capture filled from tainted state writes that state when it is called; a capture of
        // the function's own locals is its own (`p02`).  A capture is named after the variable
        // it is filled from.
        Value::FnRef(d, clos, _) if *clos != u16::MAX && write_taint != 0 => {
            if current_fn == u32::MAX || (current_fn as usize) >= data.definitions.len() {
                return None;
            }
            let def = &data.definitions[current_fn as usize];
            for name in u32::try_from(*d)
                .map_or_else(|_| Vec::new(), |d| closure_written_at(data, d, visited))
            {
                if let Some(v) = (0..def.variables.count()).find(|&v| def.variables.name(v) == name)
                    && let Some(var) = captured_param_viewed_by(def, links, v, write_taint)
                {
                    return Some(format!(" builds a closure that writes captured `{var}`"));
                }
            }
            None
        }
        other => {
            let mut found = None;
            other.for_each_child(&mut |c| {
                if found.is_none() {
                    found = walk_deep_parent_write(c, data, current_fn, taint, links, visited);
                }
            });
            found
        }
    }
}

/// `@FR-C-Shared`, @C93, P17-R1 — the captures `lambda` WRITES, by name: in its own body
/// (`mutated_captures`), through a lambda it builds over them, or every capture when its body
/// hands a capture to a function that writes that parameter or to a function value, since
/// the walk cannot tell which capture the callee reached.  Empty for a lambda that captures
/// nothing or only reads.  A capture is named after the outer variable it is filled from.
/// The fallback answers "every capture", never "none": an over-approximation can only refuse.
#[must_use]
pub fn closure_written_captures(data: &Data, lambda: u32) -> Vec<String> {
    closure_written_at(data, lambda, &mut HashSet::default())
}

fn closure_written_at(
    data: &Data,
    lambda: u32,
    visited: &mut HashSet<(u32, u64, u64)>,
) -> Vec<String> {
    let key = (lambda, u64::MAX, u64::MAX);
    if (lambda as usize) >= data.definitions.len() || !visited.insert(key) {
        return Vec::new();
    }
    let def = &data.definitions[lambda as usize];
    let rec = def.closure_record;
    let clos_attr = def.attributes.iter().position(|a| a.name == "__closure");
    let (Some(clos_attr), true) = (clos_attr, (rec as usize) < data.definitions.len()) else {
        visited.remove(&key);
        return Vec::new();
    };
    let captures: Vec<String> = data.definitions[rec as usize]
        .attributes
        .iter()
        .map(|a| a.name.clone())
        .collect();
    let clos_taint = 1u64 << clos_attr.min(63);
    let links = collect_refvar_links(def, data);
    let mut out: Vec<String> = def
        .mutated_captures
        .iter()
        .filter(|n| captures.contains(n))
        .cloned()
        .collect();
    let mut every = false;
    let mut nested = Vec::new();
    def.code.walk(&mut |node| match node {
        Value::FnRef(d, c, _) if *c != u16::MAX => {
            if let Ok(d) = u32::try_from(*d) {
                nested.push(d);
            }
        }
        Value::Call(f, args) if !every && (*f as usize) < data.definitions.len() => {
            let callee = &data.definitions[*f as usize];
            if !callee.is_loft_defined() {
                return;
            }
            for (k, a) in args.iter().enumerate() {
                if callee
                    .attributes
                    .get(k)
                    .is_some_and(|at| !at.hidden && param_can_alias_store(&at.typedef))
                    && arg_may_alias_tainted(a, def, &links, data, clos_taint)
                {
                    let callee_links = collect_refvar_links(callee, data);
                    let mask = (1u64 << k.min(63), 0);
                    if walk_deep_parent_write(&callee.code, data, *f, mask, &callee_links, visited)
                        .is_some()
                    {
                        every = true;
                    }
                }
            }
        }
        Value::CallRef(_, args)
            if args
                .iter()
                .any(|a| arg_may_alias_tainted(a, def, &links, data, clos_taint)) =>
        {
            every = true;
        }
        _ => {}
    });
    if every {
        visited.remove(&key);
        return captures;
    }
    for d in nested {
        for n in closure_written_at(data, d, visited) {
            if captures.contains(&n) && !out.contains(&n) {
                out.push(n);
            }
        }
    }
    visited.remove(&key);
    out
}

fn callref_parent_write(
    target: u16,
    args: &[Value],
    data: &Data,
    current_fn: u32,
    (write_taint, closure_taint): (u64, u64),
    links: &RefVarLinks,
) -> Option<String> {
    if current_fn == u32::MAX || (current_fn as usize) >= data.definitions.len() {
        return None;
    }
    let def = &data.definitions[current_fn as usize];
    let param_tps = if target < def.variables.count()
        && let Type::Function(ps, ..) = def.variables.tp(target).base()
    {
        Some(ps.as_slice())
    } else {
        None
    };
    for (i, a) in args.iter().enumerate() {
        let can_alias = param_tps
            .and_then(|ps| ps.get(i))
            .is_none_or(param_can_alias_store);
        if can_alias && arg_may_alias_tainted(a, def, links, data, write_taint) {
            return Some(" calls a function value with captured state".to_string());
        }
    }
    if captured_param_viewed_by(def, links, target, closure_taint).is_some() {
        return Some(" calls a captured function value".to_string());
    }
    None
}

/// True when the first argument of a `ParentWrite` op/builtin (`OpAppendVector`, `OpPushInt`,
/// `hash_set`, …) resolves to a worker-owned root variable (not viewing any tainted parameter in
/// `tainted_attrs`, or targeting a hidden return buffer).  Fallback `false` when `args[0]` has no
/// identifiable root: an unknown target can only REFUSE a write, never license one.
fn first_arg_is_untainted(
    args: &[Value],
    current_fn: u32,
    links: &RefVarLinks,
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
    captured_param_viewed_by(def, links, v, tainted_attrs).is_none()
}

/// @PLN102 @C93 — walk an accessor chain (`OpGet*(base, …)` / `OpSlotTag` / `OpRefFromChildRec` /
/// `OpVarRef` / `OpCreateStack` / `-> &T` `returned_ref` calls / `TupleGet` / `Var`,
/// span-transparent) down to its root variable.  Fallback `None` means the expression is not a
/// direct projection from a single variable, which every caller treats conservatively
/// (`first_arg_is_untainted` answers `false`; `expr_tainted_param` scans all mentioned variables).
pub(super) fn accessor_root_var(v: &Value, data: &Data) -> Option<u16> {
    match v {
        Value::Var(n) | Value::TupleGet(n, _) => Some(*n),
        Value::Span(b) => accessor_root_var(&b.1, data),
        Value::Call(d, args) if (*d as usize) < data.definitions.len() => {
            let callee = &data.definitions[*d as usize];
            let name = callee.name.as_str();
            if name.starts_with("OpGet")
                || matches!(
                    name,
                    "OpSlotTag" | "OpRefFromChildRec" | "OpVarRef" | "OpCreateStack"
                )
            {
                args.first().and_then(|a| accessor_root_var(a, data))
            } else if callee.returned_ref {
                let idx = if callee.returned_ref_param == u16::MAX {
                    0
                } else {
                    usize::from(callee.returned_ref_param)
                };
                args.get(idx).and_then(|a| accessor_root_var(a, data))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Conservative taint lookup for an expression `expr` in `def`: follows projections,
/// `Block`/`Insert` tails (so a fresh struct literal `Insert([Database(r), …, Var(r)])` reads `r`,
/// which has empty deps and is untainted), and `If` branches; for any other expression, falls back
/// to whether ANY variable mentioned anywhere in `expr` views a tainted parameter — an
/// over-approximation can only REFUSE a write, never license one.
fn expr_tainted_param(
    expr: &Value,
    def: &Definition,
    links: &RefVarLinks,
    data: &Data,
    tainted_attrs: u64,
) -> Option<String> {
    if tainted_attrs == 0 {
        return None;
    }
    if let Some(root) = accessor_root_var(expr, data) {
        return captured_param_viewed_by(def, links, root, tainted_attrs);
    }
    match expr {
        Value::Span(b) => expr_tainted_param(&b.1, def, links, data, tainted_attrs),
        Value::Block(bl) => bl
            .operators
            .last()
            .and_then(|tail| expr_tainted_param(tail, def, links, data, tainted_attrs)),
        Value::Insert(ops) => ops
            .last()
            .and_then(|tail| expr_tainted_param(tail, def, links, data, tainted_attrs)),
        Value::If(_, t, f) => expr_tainted_param(t, def, links, data, tainted_attrs)
            .or_else(|| expr_tainted_param(f, def, links, data, tainted_attrs)),
        other => {
            let mut found = None;
            other.walk(&mut |n| {
                if found.is_none()
                    && let Value::Var(v) | Value::TupleGet(v, _) = n
                {
                    found = captured_param_viewed_by(def, links, *v, tainted_attrs);
                }
            });
            found
        }
    }
}

fn arg_may_alias_tainted(
    arg: &Value,
    def: &Definition,
    links: &RefVarLinks,
    data: &Data,
    tainted_attrs: u64,
) -> bool {
    expr_tainted_param(arg, def, links, data, tainted_attrs).is_some()
}

/// @PLN102 @C93 — is this call a RAW field/element/collection/text write (`op_writes_first_arg`
/// or `op_writes_second_arg`) whose target aliases a tainted parameter of `current_fn`?
fn raw_write_to_captured(
    callee: u32,
    args: &[Value],
    current_fn: u32,
    links: &RefVarLinks,
    data: &Data,
    tainted_attrs: u64,
) -> Option<String> {
    if tainted_attrs == 0
        || (callee as usize) >= data.definitions.len()
        || current_fn == u32::MAX
        || (current_fn as usize) >= data.definitions.len()
    {
        return None;
    }
    let name = &data.definitions[callee as usize].name;
    let target = if crate::parser::op_writes_first_arg(name) {
        args.first()?
    } else if crate::parser::op_writes_second_arg(name) {
        args.get(1)?
    } else {
        return None;
    };
    let def = &data.definitions[current_fn as usize];
    expr_tainted_param(target, def, links, data, tainted_attrs)
}

/// The tainted parameter `root` is, or VIEWS through its dep / `&`-link chain, naming it — `None`
/// when the chain reaches only untainted parameters, worker-local allocations, or a hidden return
/// buffer.
fn captured_param_viewed_by(
    def: &Definition,
    links: &RefVarLinks,
    root: u16,
    tainted_attrs: u64,
) -> Option<String> {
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
                // A lambda's closure record is hidden, and is a root only where
                // `closure_written_at` asks what the lambda writes through it.
                if (a.name == "__closure" || (!a.hidden && !a.label().starts_with("__")))
                    && (tainted_attrs & (1u64 << idx.min(63))) != 0
                {
                    return Some(name.to_string());
                }
            } else if !def.variables.label(v).starts_with("__") && tainted_attrs != 0 {
                return Some(name.to_string());
            }
            continue;
        }
        stack.extend(def.variables.tp(v).depend());
        if let Some(linked) = links.get(&v) {
            stack.extend(linked.iter().copied());
        }
    }
    None
}

fn call_deep_parent_write(
    callee: u32,
    args: &[Value],
    data: &Data,
    current_fn: u32,
    taint: (u64, u64),
    links: &RefVarLinks,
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
            if first_arg_is_untainted(args, current_fn, links, data, write_taint) {
                None
            } else if callee_def.name.starts_with("Op")
                && current_fn != u32::MAX
                && let Some(root) = args.first().and_then(|a| accessor_root_var(a, data))
            {
                let def = &data.definitions[current_fn as usize];
                let name = captured_param_viewed_by(def, links, root, write_taint)
                    .unwrap_or_else(|| def.variables.name(root).to_string());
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
                        if !attr.hidden
                            && !attr.label().starts_with("__")
                            && param_can_alias_store(&attr.typedef)
                        {
                            if args.get(i).is_some_and(|a| {
                                arg_may_alias_tainted(a, from_def, links, data, write_taint)
                            }) {
                                w_mask |= 1u64 << i.min(63);
                            }
                            if args.get(i).is_some_and(|a| {
                                arg_may_alias_tainted(a, from_def, links, data, closure_taint)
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
                    let callee_links = collect_refvar_links(callee_def, data);
                    walk_deep_parent_write(
                        &callee_def.code,
                        data,
                        callee,
                        next_taint,
                        &callee_links,
                        visited,
                    )
                    .map(|chain| {
                        format!(
                            " → {}{}",
                            callee_def
                                .name
                                .strip_prefix("n_")
                                .unwrap_or(&callee_def.name),
                            chain
                        )
                    })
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
            crate::variables::VarName::written("local_v"),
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
        let h_self = d.definitions[helper as usize].variables.add_variable(
            crate::variables::VarName::written("self"),
            &ref_tp,
            &mut lex,
        );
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
        let w_ok_e = d.definitions[w_ok as usize].variables.add_variable(
            crate::variables::VarName::written("e"),
            &ref_tp,
            &mut lex,
        );
        d.definitions[w_ok as usize]
            .variables
            .become_argument(w_ok_e);
        let w_ok_local = d.definitions[w_ok as usize].variables.add_variable(
            crate::variables::VarName::written("b"),
            &ref_tp,
            &mut lex,
        );
        d.definitions[w_ok as usize].code = Value::Call(helper, vec![Value::Var(w_ok_local)]);
        assert!(worker_calls_parent_write_deep(&d, w_ok).is_none());

        // Worker 2 calls helper(e): tainted -> Some("w_param → set_n writes captured `self`").
        let w_bad = d.add_def("w_param", &pos(), DefType::Function);
        d.add_attribute(&mut lex, w_bad, "e", ref_tp.clone());
        let w_bad_e = d.definitions[w_bad as usize].variables.add_variable(
            crate::variables::VarName::written("e"),
            &ref_tp,
            &mut lex,
        );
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
