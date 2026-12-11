// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapKeep`, `@FR-L-CapOwn` — a fn member of a tuple LOCAL is one of the frame's names for
//! the closure record it holds.
//!
//! A record is released once, by the last of the frame's names to let go, and a fn local is
//! such a name: its rebind and its scope end decide, by store identity, whether it is the last
//! (`closure_keep`).  A tuple member is a name too — `t = q()` holds the record `q` built, and
//! `x = t.0`, `u = t`, a rebind of `t` and `t`'s end all name or let go of it — but a tuple has
//! no release of its own.  So each fn member of a tuple local is given a MIRROR, a fn local
//! `__tfn_<t>_<i>` that is re-read after every write of the tuple and stands for the member
//! wherever the body reads it.  The mirror is a name like any fn local, the tuple's slot only a
//! copy of it, and every question of who releases the record is the one fn locals already
//! answer.
//!
//! A member written through a per-literal backing (`__tuple_fn_N`, the parser's owner for a
//! member a call or a field read hands in) is folded into the mirror: the mirror owns the
//! record from the bind on, and the backing is left unused, so one name holds it, not two.
//!
//! The shadow of a tuple PARAMETER (`__tp_p`) holds the caller's records: its mirrors depend on
//! the parameter, which makes each a view of the caller's name, released by the caller.
//!
//! `LOFT_NO_TUPLE_FN_MIRROR=1` leaves every tuple local as the parser built it.

use crate::data::{Type, Value, v_set};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// The prefix of a mirror's name; `closure_keep` counts such a local as a name.
pub(super) const MIRROR_PREFIX: &str = "__tfn_";

/// Is `v` a mirror of a tuple member?
pub(super) fn is_mirror(function: &Function, v: u16) -> bool {
    function.is_compiler_generated(v) && function.name(v).starts_with(MIRROR_PREFIX)
}

/// Whether `tp` is a tuple with a fn member: only such a local is given mirrors.
fn holds_fn_member(tp: &Type) -> bool {
    matches!(tp.base(), Type::Tuple(members) if members.iter().any(|m| matches!(m.base(), Type::Function(..))))
}

/// The mirrors of the tuple local `t`, in member order.
pub(super) fn mirrors_of(function: &Function, t: u16) -> Vec<u16> {
    if t >= function.count() || !holds_fn_member(function.tp(t)) {
        return Vec::new();
    }
    let prefix = format!("{MIRROR_PREFIX}{t}_");
    (0..function.count())
        .filter(|&v| function.is_compiler_generated(v) && function.name(v).starts_with(&prefix))
        .collect()
}

/// Give each fn member of every tuple local a mirror, re-read after each write of the tuple,
/// and read the mirror wherever the body reads the member.
pub(super) fn mirror_tuple_fn_members(code: &mut Value, function: &mut Function) {
    if crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_FN_MIRROR").is_some()) {
        return;
    }
    if !(0..function.count()).any(|v| !function.is_argument(v) && holds_fn_member(function.tp(v))) {
        return;
    }
    let mut written: Vec<u16> = Vec::new();
    code.walk(&mut |n| {
        if let Value::Set(t, _) | Value::TuplePut(t, _, _) = n.unspan()
            && !written.contains(t)
        {
            written.push(*t);
        }
    });
    let mut mirrors: HashMap<(u16, u16), u16> = HashMap::default();
    for t in written {
        if t >= function.count() || function.is_argument(t) {
            continue;
        }
        let Type::Tuple(members) = function.tp(t).base().clone() else {
            continue;
        };
        let param = function.promoted_from(t);
        let param = (param < function.count() && function.is_argument(param)).then_some(param);
        let mut plain = members.clone();
        for (i, m) in members.iter().enumerate() {
            if !matches!(m.base(), Type::Function(..)) {
                continue;
            }
            let own = m.without_deps();
            plain[i] = own.clone();
            let tp = param.map_or_else(|| own.clone(), |p| own.depending(p));
            let i = i as u16;
            let mirror = function.add_temp_var(&format!("{MIRROR_PREFIX}{t}_{i}"), &tp);
            mirrors.insert((t, i), mirror);
        }
        if param.is_none() && plain != members {
            let whole = if matches!(function.tp(t), Type::Optional(_)) {
                Type::optional(Type::Tuple(plain))
            } else {
                Type::Tuple(plain)
            };
            function.set_type(t, whole);
        }
    }
    if mirrors.is_empty() {
        return;
    }
    rewrite(code, &mirrors, function);
}

/// The mirror refreshes after a write of `t`: one `mirror = t.i` per mirrored member.
fn refreshes(t: u16, only: Option<u16>, mirrors: &HashMap<(u16, u16), u16>) -> Vec<Value> {
    let mut out: Vec<(u16, Value)> = mirrors
        .iter()
        .filter(|((x, i), _)| *x == t && only.is_none_or(|o| o == *i))
        .map(|((_, i), m)| (*i, v_set(*m, Value::TupleGet(t, *i))))
        .collect();
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, s)| s).collect()
}

/// A literal member handed in through a per-literal backing (`{ __tuple_fn_N = src; __tuple_fn_N }`)
/// as its source alone: the mirror takes the record over.
fn fold_backing(member: &mut Value, function: &Function) {
    let Value::Block(bl) = member.unspan() else {
        return;
    };
    if bl.name != "tuple_member_copy" || bl.operators.len() != 2 {
        return;
    }
    let (Value::Set(w, src), Value::Var(r)) = (bl.operators[0].unspan(), bl.operators[1].unspan())
    else {
        return;
    };
    if w != r || !function.label(*w).starts_with("__tuple_fn") {
        return;
    }
    let src = (**src).clone();
    *member.unspan_mut() = src;
}

/// A write of a mirrored tuple — `Set` or `TuplePut` — with its backings folded, and the
/// refreshes that follow it; `None` for any other node.
fn mirrored_write(
    node: &mut Value,
    mirrors: &HashMap<(u16, u16), u16>,
    function: &Function,
) -> Option<Vec<Value>> {
    let (t, only) = match node.unspan_mut() {
        // A null write is the head's pre-initialisation: the mirror starts null itself, and a
        // null tuple's fn member is no fn-ref to read.
        Value::Set(_, rhs) if matches!(rhs.unspan(), Value::Null) => return None,
        Value::Set(t, rhs) if mirrors.keys().any(|(x, _)| x == t) => {
            if let Value::Tuple(members) = rhs.unspan_mut() {
                for (i, m) in members.iter_mut().enumerate() {
                    if mirrors.contains_key(&(*t, i as u16)) {
                        fold_backing(m, function);
                    }
                }
            }
            (*t, None)
        }
        Value::TuplePut(t, i, _) if mirrors.contains_key(&(*t, *i)) => (*t, Some(*i)),
        _ => return None,
    };
    Some(refreshes(t, only, mirrors))
}

/// Read each mirrored member through its mirror, and refresh the mirrors after each write.  A
/// write that is a statement of a block is followed by its refreshes as statements of their own,
/// so the scope pass meets each as the rebind of a fn local it is; any other write is wrapped
/// with them in an `Insert`.
fn rewrite(code: &mut Value, mirrors: &HashMap<(u16, u16), u16>, function: &Function) {
    if let Value::Block(bl) = code.unspan_mut() {
        let mut ops = Vec::with_capacity(bl.operators.len());
        for mut op in std::mem::take(&mut bl.operators) {
            let after = if matches!(op.unspan(), Value::Set(..) | Value::TuplePut(..)) {
                op.unspan_mut()
                    .for_each_child_mut(&mut |c| rewrite(c, mirrors, function));
                mirrored_write(&mut op, mirrors, function)
            } else {
                rewrite(&mut op, mirrors, function);
                None
            };
            ops.push(op);
            ops.extend(after.unwrap_or_default());
        }
        bl.operators = ops;
        return;
    }
    code.unspan_mut()
        .for_each_child_mut(&mut |c| rewrite(c, mirrors, function));
    if let Value::TupleGet(t, i) = code.unspan()
        && let Some(m) = mirrors.get(&(*t, *i))
    {
        *code.unspan_mut() = Value::Var(*m);
        return;
    }
    if let Some(after) = mirrored_write(code, mirrors, function) {
        let node = code.unspan_mut();
        let write = std::mem::replace(node, Value::Null);
        let mut ops = vec![write];
        ops.extend(after);
        *node = Value::Insert(ops);
    }
}
