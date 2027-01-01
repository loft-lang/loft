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
    let worker_name = def.name.strip_prefix("n_").unwrap_or(&def.name).to_string();
    // @PLN249 B10 — a worker placed from its header answers as its body did.
    let found = if let Some(fact) = super::placed_fact(data, worker_d_nr, super::FACT_PAR_WRITE) {
        fact.and_then(|t| fact_entry(t, "W"))
    } else {
        worker_chain(data, worker_d_nr, &mut DeepWalk::default())
    };
    found.map(|chain| {
        if worker_name.starts_with("__par_") {
            chain.strip_prefix(" → ").unwrap_or(&chain).to_string()
        } else if chain == worker_name {
            chain
        } else {
            format!("{worker_name}{chain}")
        }
    })
}

/// The worker walk of [`worker_calls_parent_write_deep`] over `d`'s own body: the chain before
/// the worker's name is put in front of it.
fn worker_chain(data: &Data, d: u32, walk: &mut DeepWalk) -> Option<String> {
    let def = &data.definitions[d as usize];
    let def_body = &data.bodies[d as usize];
    if matches!(def_body.code, Value::Null) {
        return None;
    }
    let write_taint = visible_param_bits(def, 0);
    // Root parameter 0 is an element of the `par` source collection, where `@C116` already
    // prohibits capturing closures and structs carrying them; standalone
    // structs passed in extra slots `1..n` have no collection gate and may hold a closure.
    let closure_taint = visible_param_bits(def, 1);
    let links = collect_refvar_links(def_body, data);
    walk.root();
    walk_deep_parent_write(
        &def_body.code,
        data,
        d,
        (write_taint, closure_taint),
        &links,
        walk,
    )
}

/// `@FR-I-Snapshot` — what the walk of a keyed collection reads its elements from: a snapshot, kept
/// beside the collection where its store may be written and in a store of its own where a worker
/// or an arm only reads it.
const WALK_SNAPSHOTS: [&str; 5] = [
    "n_hash_sorted",
    "n_hash_unsorted",
    "n_radix_sorted",
    "n_trie_prefix",
    "n_spatial_range",
];

/// A function entered with a taint: `(function, write taint, closure taint)`.
type WalkKey = (u32, u64, u64);

/// The state of one deep parent-write walk, and what walks share.
///
/// Within a walk a function entered once is not entered again (`visited`): every arm returns
/// on its first found write, so a second entry of a function already left found nothing.
/// Across walks `reaches_none` remembers each entry that found nothing and did not stop at a
/// function still being walked (one of `stack` below it): nothing is reachable from it, so
/// in any walk it answers nothing, and so does every function it reaches — skipping it changes
/// neither an answer nor the chain a found write reports.  An entry that stopped at one
/// still being walked is `partial`: reaching it again counts as stopping at the bottom.
#[derive(Default)]
pub(super) struct DeepWalk {
    visited: HashSet<WalkKey>,
    stack: Vec<WalkKey>,
    /// The lowest place in `stack` an entry under way stopped at.
    low: usize,
    partial: HashSet<WalkKey>,
    reaches_none: HashSet<WalkKey>,
    /// Set for the walk of an arm ([`arm_write_refusals`]): the functions the program takes as a
    /// value, which a call through one is asked against.
    values: Option<Vec<u32>>,
}

impl DeepWalk {
    /// Start a walk from a new root, keeping what earlier walks found.
    fn root(&mut self) {
        self.visited.clear();
        self.stack.clear();
        self.partial.clear();
        self.low = usize::MAX;
    }
}

/// Map each local `Type::RefVar(_)` binding (`p = &bag.n`, `_plink_1 = slot_n(bag)`, …) in `def`
/// to the variables its link-install / repoint statements (`@FR-B-Ref-Intro`, `@FR-B-Ref-Repoint`)
/// point at, so scalar/text place links carry provenance even when the pointee type has no `Deps`.
fn collect_refvar_links(def_body: &crate::data::Body, data: &Data) -> RefVarLinks {
    let mut links: RefVarLinks = HashMap::default();
    def_body.code.walk(&mut |node| {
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
            && *v < def_body.variables.count()
            && ((matches!(def_body.variables.tp(*v).base(), Type::RefVar(_))
                && crate::scopes::link_set_repoints(data, &def_body.variables, *v, rhs))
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
#[expect(
    clippy::too_many_lines,
    reason = "one arm per IR shape a parent write can hide in, so the fallback is the only route past them"
)]
fn walk_deep_parent_write(
    value: &Value,
    data: &Data,
    current_fn: u32,
    taint: (u64, u64),
    links: &RefVarLinks,
    visited: &mut DeepWalk,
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
            let through = if visited.values.is_some() {
                callref_arm_write(*target, args, data, current_fn, taint, links, visited)
            } else {
                callref_parent_write(*target, args, data, current_fn, taint, links)
            };
            if let Some(reason) = through {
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
                let def_body = &data.bodies[current_fn as usize];
                if *v < def_body.variables.count()
                    && matches!(def_body.variables.tp(*v).base(), Type::RefVar(_))
                    && !crate::scopes::link_set_repoints(data, &def_body.variables, *v, rhs)
                    && let Some(var) =
                        captured_param_viewed_by(def, def_body, links, *v, write_taint)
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
            let def_body = &data.bodies[current_fn as usize];
            for name in u32::try_from(*d)
                .map_or_else(|_| Vec::new(), |d| closure_written_at(data, d, visited))
            {
                if let Some(v) =
                    (0..def_body.variables.count()).find(|&v| def_body.variables.name(v) == name)
                    && let Some(var) =
                        captured_param_viewed_by(def, def_body, links, v, write_taint)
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
    closure_written_at(data, lambda, &mut DeepWalk::default())
}

fn closure_written_at(data: &Data, lambda: u32, visited: &mut DeepWalk) -> Vec<String> {
    let key = (lambda, u64::MAX, u64::MAX);
    if (lambda as usize) >= data.definitions.len() || !visited.visited.insert(key) {
        return Vec::new();
    }
    let def = &data.definitions[lambda as usize];
    let def_body = &data.bodies[lambda as usize];
    let rec = def.closure_record;
    let clos_attr = def.attributes.iter().position(|a| a.name == "__closure");
    let (Some(clos_attr), true) = (clos_attr, (rec as usize) < data.definitions.len()) else {
        visited.visited.remove(&key);
        return Vec::new();
    };
    let captures: Vec<String> = data.definitions[rec as usize]
        .attributes
        .iter()
        .map(|a| a.name.clone())
        .collect();
    let clos_taint = 1u64 << clos_attr.min(63);
    let links = collect_refvar_links(def_body, data);
    // The body writes a capture by its spelling; the slot bears the variable's own name.
    let written = |slot: &String| {
        let spelled = crate::variables::author_spelling(slot);
        let mutated = &def.mutated_captures;
        mutated.contains(slot) || mutated.contains(&spelled)
    };
    let mut out: Vec<String> = captures.iter().filter(|c| written(c)).cloned().collect();
    let mut every = false;
    let mut nested = Vec::new();
    def_body.code.walk(&mut |node| match node {
        Value::FnRef(d, c, _) if *c != u16::MAX => {
            if let Ok(d) = u32::try_from(*d) {
                nested.push(d);
            }
        }
        Value::Call(f, args) if !every && (*f as usize) < data.definitions.len() => {
            let callee = &data.definitions[*f as usize];
            let callee_body = &data.bodies[*f as usize];
            if !data.loft_defined(*f) {
                return;
            }
            // `@FR-C-Arms` — a callee placed from its header answers from the chains its body gave.
            let placed = super::placed_fact(data, *f, super::FACT_PAR_WRITE);
            for (k, a) in args.iter().enumerate() {
                if callee
                    .attributes
                    .get(k)
                    .is_some_and(|at| !at.hidden && param_can_alias_store(&at.typedef))
                    && arg_may_alias_tainted(a, def, def_body, &links, data, clos_taint)
                {
                    let mask = (1u64 << k.min(63), 0);
                    let writes = if let Some(fact) = placed {
                        fact.and_then(|t| placed_chain(t, mask))
                    } else {
                        let callee_links = collect_refvar_links(callee_body, data);
                        walk_deep_parent_write(
                            &callee_body.code,
                            data,
                            *f,
                            mask,
                            &callee_links,
                            visited,
                        )
                    };
                    if writes.is_some() {
                        every = true;
                    }
                }
            }
        }
        Value::CallRef(_, args)
            if args
                .iter()
                .any(|a| arg_may_alias_tainted(a, def, def_body, &links, data, clos_taint)) =>
        {
            every = true;
        }
        _ => {}
    });
    if every {
        visited.visited.remove(&key);
        return captures;
    }
    for d in nested {
        for n in closure_written_at(data, d, visited) {
            if captures.contains(&n) && !out.contains(&n) {
                out.push(n);
            }
        }
    }
    visited.visited.remove(&key);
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
    let def_body = &data.bodies[current_fn as usize];
    let param_tps = if target < def_body.variables.count()
        && let Type::Function(ps, ..) = def_body.variables.tp(target).base()
    {
        Some(ps.as_slice())
    } else {
        None
    };
    for (i, a) in args.iter().enumerate() {
        let can_alias = param_tps
            .and_then(|ps| ps.get(i))
            .is_none_or(param_can_alias_store);
        if can_alias && arg_may_alias_tainted(a, def, def_body, links, data, write_taint) {
            return Some(" calls a function value with captured state".to_string());
        }
    }
    if captured_param_viewed_by(def, def_body, links, target, closure_taint).is_some() {
        return Some(" calls a captured function value".to_string());
    }
    None
}

/// [`callref_parent_write`] for an arm, which may call a function value with what it reads: a
/// write only where some function the program takes as a value, of the called type, writes the
/// parameter the captured state goes to.
fn callref_arm_write(
    target: u16,
    args: &[Value],
    data: &Data,
    current_fn: u32,
    (write_taint, _): (u64, u64),
    links: &RefVarLinks,
    walk: &mut DeepWalk,
) -> Option<String> {
    let def = data.definitions.get(current_fn as usize)?;
    let def_body = data.body(current_fn);
    let mask = args.iter().enumerate().fold(0u64, |m, (i, a)| {
        if arg_may_alias_tainted(a, def, def_body, links, data, write_taint) {
            m | 1u64 << i.min(63)
        } else {
            m
        }
    });
    let shape = match def_body.variables.tp(target).base() {
        Type::Function(ps, ..) if mask != 0 => ps.clone(),
        _ => return None,
    };
    let values = walk.values.clone().unwrap_or_default();
    values.into_iter().find_map(|f| {
        let callee = &data.definitions[f as usize];
        let callee_body = &data.bodies[f as usize];
        let shown: Vec<&crate::data::Attribute> =
            callee.attributes.iter().filter(|a| !a.hidden).collect();
        let fits = shown.len() == shape.len()
            && shown
                .iter()
                .zip(&shape)
                .all(|(a, tp)| a.typedef.without_deps() == tp.without_deps());
        let key = (f, mask, 0);
        if !fits || !walk.visited.insert(key) {
            return None;
        }
        let tainted = shown.iter().enumerate().fold(mask, |m, (i, a)| {
            if param_can_alias_store(&a.typedef) {
                m
            } else {
                m & !(1u64 << i.min(63))
            }
        });
        let callee_links = collect_refvar_links(callee_body, data);
        walk_deep_parent_write(
            &callee_body.code,
            data,
            f,
            (tainted, 0),
            &callee_links,
            walk,
        )
        .map(|_| " calls a function value that writes captured state".to_string())
    })
}

/// `@FR-C-Arms` — the writes an arm of a `parallel` block makes to what is around it through a
/// view, a link, a closure or a function it calls: the arm has a copy of the enclosing state, so
/// such a write is refused.  (The parser refuses the write that names the enclosing local.)
///
/// An arm is asked as a worker whose parameters are the enclosing locals it names: `data` takes a
/// copy of the function that marks them so, for the time of the question.
#[must_use]
pub fn arm_write_refusals(data: &mut Data) -> Vec<super::ReshapeRefusal> {
    let mut out = Vec::new();
    for d in 0..data.definitions() {
        let def_body = data.body(d);
        if def_body.variables.done {
            continue;
        }
        let mut arms: Vec<Value> = Vec::new();
        def_body.code.walk(&mut |n| {
            if let Value::Parallel(ls) = n {
                arms.extend(ls.iter().cloned());
            }
        });
        if arms.is_empty() {
            continue;
        }
        let links = collect_refvar_links(def_body, data);
        let mut walk = DeepWalk {
            values: Some(functions_taken_as_values(data)),
            ..DeepWalk::default()
        };
        let own = data.def(d).clone();
        let own_body = data.body(d).clone();
        for arm in arms {
            let mut asked = own_body.clone();
            for v in enclosing_locals(&arm) {
                asked.variables.become_argument(v);
            }
            let as_worker = data.definitions();
            data.definitions.push(own.clone());
            data.bodies.push(asked);
            let statements = match arm.unspan() {
                Value::Block(b) => b.operators.as_slice(),
                _ => std::slice::from_ref(&arm),
            };
            let mut at = own.position.line;
            for s in statements {
                match s {
                    Value::Span(b) => at = b.0.line,
                    Value::Line(l) => at = *l,
                    _ => {}
                }
                walk.root();
                let taint = (u64::MAX, 0);
                if let Some(chain) =
                    walk_deep_parent_write(s, data, as_worker, taint, &links, &mut walk)
                {
                    out.push(super::ReshapeRefusal {
                        file: own.position.file.to_string(),
                        line: at,
                        message: format!(
                            "an arm of this `parallel` block{chain} — an arm runs over its own \
                             copy of what is around it, so the write would be lost: write a \
                             copy made in the arm, or make the change before or after the block"
                        ),
                    });
                    break;
                }
            }
            data.definitions.pop();
            data.bodies.pop();
        }
    }
    out
}

/// What `arm` names and does not bind: the enclosing locals it reads.
fn enclosing_locals(arm: &Value) -> Vec<u16> {
    let (mut named, mut bound) = (Vec::new(), Vec::new());
    arm.walk(&mut |n| {
        named.extend(n.frame_var());
        if let Value::Set(v, _) = n {
            bound.push(*v);
        }
    });
    named.sort_unstable();
    named.dedup();
    named.retain(|v| !bound.contains(v));
    named
}

/// The functions some body takes as a value.  A `FnRef` names one; a function without captures is
/// its bare number as well, where a function is expected: in a bind, a `return`, an argument.
pub(crate) fn functions_taken_as_values(data: &Data) -> Vec<u32> {
    let mut out = Vec::new();
    for d in 0..data.definitions() {
        let body = data.body(d);
        let returned = data.def(d).returned();
        if let Value::Block(b) = body.code.unspan()
            && let Some(last) = b.operators.last()
        {
            bare_numbers(last, returned, &mut out);
        }
        body.code.walk(&mut |n| match n {
            Value::FnRef(f, ..) => out.extend(u32::try_from(*f)),
            Value::Set(v, given) => bare_numbers(given, body.variables.tp(*v), &mut out),
            Value::Return(given) => bare_numbers(given, returned, &mut out),
            Value::Call(callee, args) => {
                for (given, a) in args.iter().zip(data.def(*callee).attributes()) {
                    bare_numbers(given, &a.typedef, &mut out);
                }
            }
            Value::CallRef(v, args) => {
                if let Type::Function(wanted, ..) = body.variables.tp(*v).base() {
                    for (given, tp) in args.iter().zip(wanted) {
                        bare_numbers(given, tp, &mut out);
                    }
                }
            }
            _ => {}
        });
    }
    out.retain(|f| *f < data.definitions());
    out.sort_unstable();
    out.dedup();
    out
}

/// The functions `given` names by their number, where a value of type `wanted` is expected.  Any
/// other node is a value a bind, a call or a `FnRef` elsewhere brought in, and is found there.
fn bare_numbers(given: &Value, wanted: &Type, out: &mut Vec<u32>) {
    if !matches!(wanted.base(), Type::Function(..)) {
        return;
    }
    match given.unspan() {
        Value::Int(f) => out.extend(u32::try_from(*f)),
        Value::If(_, yes, no) => {
            bare_numbers(yes, wanted, out);
            bare_numbers(no, wanted, out);
        }
        Value::Block(b) => {
            if let Some(last) = b.operators.last() {
                bare_numbers(last, wanted, out);
            }
        }
        Value::Insert(steps) => {
            if let Some(last) = steps.last() {
                bare_numbers(last, wanted, out);
            }
        }
        _ => {}
    }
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
    let def_body = &data.bodies[current_fn as usize];
    captured_param_viewed_by(def, def_body, links, v, tainted_attrs).is_none()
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
    def_body: &crate::data::Body,
    links: &RefVarLinks,
    data: &Data,
    tainted_attrs: u64,
) -> Option<String> {
    if tainted_attrs == 0 {
        return None;
    }
    if let Some(root) = accessor_root_var(expr, data) {
        return captured_param_viewed_by(def, def_body, links, root, tainted_attrs);
    }
    match expr {
        Value::Span(b) => expr_tainted_param(&b.1, def, def_body, links, data, tainted_attrs),
        Value::Block(bl) => bl
            .operators
            .last()
            .and_then(|tail| expr_tainted_param(tail, def, def_body, links, data, tainted_attrs)),
        Value::Insert(ops) => ops
            .last()
            .and_then(|tail| expr_tainted_param(tail, def, def_body, links, data, tainted_attrs)),
        Value::If(_, t, f) => expr_tainted_param(t, def, def_body, links, data, tainted_attrs)
            .or_else(|| expr_tainted_param(f, def, def_body, links, data, tainted_attrs)),
        other => {
            let mut found = None;
            other.walk(&mut |n| {
                if found.is_none()
                    && let Value::Var(v) | Value::TupleGet(v, _) = n
                {
                    found = captured_param_viewed_by(def, def_body, links, *v, tainted_attrs);
                }
            });
            found
        }
    }
}

fn arg_may_alias_tainted(
    arg: &Value,
    def: &Definition,
    def_body: &crate::data::Body,
    links: &RefVarLinks,
    data: &Data,
    tainted_attrs: u64,
) -> bool {
    expr_tainted_param(arg, def, def_body, links, data, tainted_attrs).is_some()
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
    let def_body = &data.bodies[current_fn as usize];
    expr_tainted_param(target, def, def_body, links, data, tainted_attrs)
}

/// The tainted parameter `root` is, or VIEWS through its dep / `&`-link chain, naming it — `None`
/// when the chain reaches only untainted parameters, worker-local allocations, or a hidden return
/// buffer.
fn captured_param_viewed_by(
    def: &Definition,
    def_body: &crate::data::Body,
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
        if !seen.insert(v) || v >= def_body.variables.count() {
            continue;
        }
        if def_body.variables.is_argument(v) {
            let name = def_body.variables.name(v);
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
            } else if !def_body.variables.label(v).starts_with("__") && tainted_attrs != 0 {
                return Some(name.to_string());
            }
            continue;
        }
        // A text local holds its own bytes, whatever its text was read from.
        if !matches!(def_body.variables.tp(v).base(), Type::Text(_)) {
            stack.extend(def_body.variables.tp(v).depend());
        }
        if let Some(linked) = links.get(&v) {
            stack.extend(linked.iter().copied());
        }
    }
    None
}

/// The taint `callee_def` starts with when called with `args` from `current_fn` under `taint`:
/// each parameter that may alias a store an argument tainted, as a bit of the write mask and of
/// the closure mask.
fn callee_taint(
    callee_def: &crate::data::Definition,
    args: &[Value],
    data: &Data,
    current_fn: u32,
    taint: (u64, u64),
    links: &RefVarLinks,
) -> (u64, u64) {
    let (write_taint, closure_taint) = taint;
    if current_fn != u32::MAX
        && (current_fn as usize) < data.definitions.len()
        && !callee_def.attributes.is_empty()
    {
        let from_def = &data.definitions[current_fn as usize];
        let from_def_body = &data.bodies[current_fn as usize];
        let mut w_mask = 0u64;
        let mut c_mask = 0u64;
        for (i, attr) in callee_def.attributes.iter().enumerate() {
            if !attr.hidden
                && !attr.label().starts_with("__")
                && param_can_alias_store(&attr.typedef)
            {
                if args.get(i).is_some_and(|a| {
                    arg_may_alias_tainted(a, from_def, from_def_body, links, data, write_taint)
                }) {
                    w_mask |= 1u64 << i.min(63);
                }
                if args.get(i).is_some_and(|a| {
                    arg_may_alias_tainted(
                        a,
                        from_def,
                        data.body(current_fn),
                        links,
                        data,
                        closure_taint,
                    )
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
    }
}

fn call_deep_parent_write(
    callee: u32,
    args: &[Value],
    data: &Data,
    current_fn: u32,
    taint: (u64, u64),
    links: &RefVarLinks,
    visited: &mut DeepWalk,
) -> Option<String> {
    let (write_taint, _) = taint;
    if callee == u32::MAX || (callee as usize) >= data.definitions.len() {
        return None;
    }
    let callee_def = &data.definitions[callee as usize];
    let callee_def_body = &data.bodies[callee as usize];
    match callee_def.purity {
        Purity::Pure
        | Purity::Impure(
            ImpureCategory::HostIo
            | ImpureCategory::Prng
            | ImpureCategory::Io
            | ImpureCategory::ParCall,
        ) => None,
        Purity::Impure(ImpureCategory::ParentWrite)
            if WALK_SNAPSHOTS.contains(&callee_def.name.as_str()) =>
        {
            None
        }
        Purity::Impure(ImpureCategory::ParentWrite) => {
            if first_arg_is_untainted(args, current_fn, links, data, write_taint) {
                None
            } else if callee_def.name.starts_with("Op")
                && current_fn != u32::MAX
                && let Some(root) = args.first().and_then(|a| accessor_root_var(a, data))
            {
                let def = &data.definitions[current_fn as usize];
                let def_body = &data.bodies[current_fn as usize];
                let name = captured_param_viewed_by(def, def_body, links, root, write_taint)
                    .unwrap_or_else(|| def_body.variables.name(root).to_string());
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
            // @PLN249 B10 — a callee placed from its header answers from the chains its body
            // gave, one per tainted parameter.
            let placed = super::placed_fact(data, callee, super::FACT_PAR_WRITE);
            if placed.is_none() && matches!(callee_def_body.code, Value::Null) {
                None
            } else {
                let next_taint = callee_taint(callee_def, args, data, current_fn, taint, links);
                let key = (callee, next_taint.0, next_taint.1);
                if visited.reaches_none.contains(&key) {
                    None
                } else if visited.visited.insert(key) {
                    let depth = visited.stack.len();
                    visited.stack.push(key);
                    let outer = std::mem::replace(&mut visited.low, usize::MAX);
                    let found = if let Some(fact) = placed {
                        fact.and_then(|t| placed_chain(t, next_taint))
                    } else {
                        let callee_links = collect_refvar_links(callee_def_body, data);
                        walk_deep_parent_write(
                            &callee_def_body.code,
                            data,
                            callee,
                            next_taint,
                            &callee_links,
                            visited,
                        )
                    };
                    visited.stack.pop();
                    if found.is_none() {
                        if visited.low >= depth {
                            visited.reaches_none.insert(key);
                        } else {
                            visited.partial.insert(key);
                        }
                    }
                    visited.low = visited.low.min(outer);
                    found.map(|chain| {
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
                    if let Some(at) = visited.stack.iter().position(|k| *k == key) {
                        visited.low = visited.low.min(at);
                    } else if visited.partial.contains(&key) {
                        visited.low = 0;
                    }
                    None
                }
            }
        }
    }
}

/// The deep parent-write chains of every loft function as a header carries them, the walks
/// sharing what they found ([`DeepWalk`]): the worker
/// walk's (`W`, [`worker_chain`]), the chain with nothing tainted (`n`), and with each
/// parameter that can alias a store tainted alone, for writes (`w<i>`) and for closures
/// (`c<i>`).  A found write is due to one tainted source, so a caller's taint reads the answer
/// back from these (`placed_chain`).  Entries apart by `\u{1e}`, key and chain by `\u{1f}`.
pub(super) fn par_write_facts(data: &Data) -> std::collections::HashMap<u32, String> {
    let mut walk = DeepWalk::default();
    (0..data.definitions())
        .filter(|&d| data.has_loft_body(d))
        .filter_map(|d| Some((d, par_write_fact(data, d, &mut walk)?)))
        .collect()
}

fn par_write_fact(data: &Data, d: u32, deep: &mut DeepWalk) -> Option<String> {
    let def = &data.definitions[d as usize];
    let def_body = &data.bodies[d as usize];
    if matches!(def_body.code, Value::Null) {
        return None;
    }
    let mut entries: Vec<String> = Vec::new();
    if let Some(chain) = worker_chain(data, d, deep) {
        entries.push(format!("W\u{1f}{chain}"));
    }
    let links = collect_refvar_links(def_body, data);
    let mut walk = |taint: (u64, u64)| {
        deep.root();
        walk_deep_parent_write(&def_body.code, data, d, taint, &links, deep)
    };
    if let Some(chain) = walk((0, 0)) {
        entries.push(format!("n\u{1f}{chain}"));
    }
    for (i, attr) in def.attributes.iter().enumerate().take(64) {
        if attr.hidden || attr.label().starts_with("__") || !param_can_alias_store(&attr.typedef) {
            continue;
        }
        let bit = 1u64 << i;
        if let Some(chain) = walk((bit, 0)) {
            entries.push(format!("w{i}\u{1f}{chain}"));
        }
        if let Some(chain) = walk((0, bit)) {
            entries.push(format!("c{i}\u{1f}{chain}"));
        }
    }
    (!entries.is_empty()).then(|| entries.join("\u{1e}"))
}

/// The chain a placed callee's header gives for `taint`: the first tainted write parameter's,
/// then the first tainted closure parameter's, then the untainted one.
fn fact_entry(text: &str, key: &str) -> Option<String> {
    text.split('\u{1e}').find_map(|e| {
        e.split_once('\u{1f}')
            .filter(|(k, _)| *k == key)
            .map(|(_, c)| c.to_string())
    })
}

fn placed_chain(text: &str, taint: (u64, u64)) -> Option<String> {
    let get = |key: &str| fact_entry(text, key);
    let (w, c) = taint;
    (0..64)
        .filter(|i| w & (1u64 << i) != 0)
        .find_map(|i| get(&format!("w{i}")))
        .or_else(|| {
            (0..64)
                .filter(|i| c & (1u64 << i) != 0)
                .find_map(|i| get(&format!("c{i}")))
        })
        .or_else(|| get("n"))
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
        d.bodies[worker as usize].code = Value::Return(Box::new(Value::Call(bad, vec![])));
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
        d.bodies[helper as usize].code = Value::Call(bad, vec![]);
        let worker = d.add_def("worker", &pos(), DefType::Function);
        d.bodies[worker as usize].code = Value::Call(helper, vec![]);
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
        d.bodies[worker as usize].code = Value::Call(op, vec![]);
        assert!(worker_calls_parent_write_deep(&d, worker).is_none());
    }

    #[test]
    fn deep_handles_recursive_user_fn() {
        let mut d = Data::new();
        let worker = d.add_def("worker", &pos(), DefType::Function);
        d.bodies[worker as usize].code = Value::Call(worker, vec![]);
        assert!(worker_calls_parent_write_deep(&d, worker).is_none());
    }

    #[test]
    fn deep_par_call_callee_is_safe() {
        let mut d = Data::new();
        let pf = d.add_def("parallel_queue", &pos(), DefType::Function);
        d.definitions[pf as usize].purity = Purity::Impure(ImpureCategory::ParCall);
        let worker = d.add_def("worker", &pos(), DefType::Function);
        d.bodies[worker as usize].code = Value::Call(pf, vec![]);
        assert!(worker_calls_parent_write_deep(&d, worker).is_none());
    }

    #[test]
    fn deep_local_arg_to_parent_write_is_safe() {
        let mut d = Data::new();
        let mut lex = Lexer::from_str("", "test");
        let bad = d.add_def("OpAppendVector", &pos(), DefType::Function);
        d.definitions[bad as usize].purity = Purity::Impure(ImpureCategory::ParentWrite);
        let worker = d.add_def("worker", &pos(), DefType::Function);
        let v = d.bodies[worker as usize].variables.add_variable(
            crate::variables::VarName::written("local_v"),
            &Type::Boolean,
            &mut lex,
        );
        d.bodies[worker as usize].code = Value::Call(bad, vec![Value::Var(v)]);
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
        let h_self = d.bodies[helper as usize].variables.add_variable(
            crate::variables::VarName::written("self"),
            &ref_tp,
            &mut lex,
        );
        d.bodies[helper as usize].variables.become_argument(h_self);
        d.bodies[helper as usize].code = Value::Call(
            set_op,
            vec![Value::Var(h_self), Value::Int(0), Value::Int(9)],
        );

        // Worker 1 calls helper(local_box): untainted -> None.
        let w_ok = d.add_def("w_local", &pos(), DefType::Function);
        d.add_attribute(&mut lex, w_ok, "e", ref_tp.clone());
        let w_ok_e = d.bodies[w_ok as usize].variables.add_variable(
            crate::variables::VarName::written("e"),
            &ref_tp,
            &mut lex,
        );
        d.bodies[w_ok as usize].variables.become_argument(w_ok_e);
        let w_ok_local = d.bodies[w_ok as usize].variables.add_variable(
            crate::variables::VarName::written("b"),
            &ref_tp,
            &mut lex,
        );
        d.bodies[w_ok as usize].code = Value::Call(helper, vec![Value::Var(w_ok_local)]);
        assert!(worker_calls_parent_write_deep(&d, w_ok).is_none());

        // Worker 2 calls helper(e): tainted -> Some("w_param → set_n writes captured `self`").
        let w_bad = d.add_def("w_param", &pos(), DefType::Function);
        d.add_attribute(&mut lex, w_bad, "e", ref_tp.clone());
        let w_bad_e = d.bodies[w_bad as usize].variables.add_variable(
            crate::variables::VarName::written("e"),
            &ref_tp,
            &mut lex,
        );
        d.bodies[w_bad as usize].variables.become_argument(w_bad_e);
        d.bodies[w_bad as usize].code = Value::Call(helper, vec![Value::Var(w_bad_e)]);
        let got = worker_calls_parent_write_deep(&d, w_bad);
        assert_eq!(
            got.as_deref(),
            Some("w_param → set_n writes captured `self`")
        );
    }
}
