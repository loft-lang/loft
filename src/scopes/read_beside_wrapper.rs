// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` (loft#3481) — a value the pass reads after a closure over it went into another.
//!
//! `p = P { a: i }; f = fn() { p.a }; a = wrap(f); s += p.a;` in a loop: the closure `a` keeps
//! holds `f`'s, and that one owns `p`'s store.  A record takes a store from its local only where
//! nothing reads the local after the build (`closure_keep::dead_after_each`), so the later read
//! kept store and record with the frame, which released both under `a` in the next pass.  The
//! reads after the build go by a second name, which owns nothing (`v = OpRefAlias(p)`): `p` is
//! then read by nothing after the build, and its store moves.
//!
//! The second name is good to the end of the pass: `f` holds the closure that long, whatever `a`
//! is given meanwhile.  So it is made where the one build that captures `p` is given to a call
//! that wraps it, and every later mention only reads or writes a place in `p`.
//! `LOFT_NO_READ_BESIDE_WRAPPER=1` leaves the reads on the local.

use crate::data::{Data, Type, Value, v_set};
use crate::fxhash::FxHashSet as HashSet;
use crate::variables::Function;

const BUILD: &str = "fn_ref_with_closure";

pub(super) fn name_later_reads(code: &mut Value, vars: &mut Function, data: &Data) {
    if crate::env_once!(crate::keys::env_set("LOFT_NO_READ_BESIDE_WRAPPER")) {
        return;
    }
    let wrapped = wrapped_builds(code, data);
    if wrapped.is_empty() {
        return;
    }
    let mut captured: Vec<u16> = Vec::new();
    code.walk(&mut |n| {
        if let Value::Block(b) = n
            && b.name == BUILD
        {
            captured.extend(b.operators.iter().filter_map(|o| capture(o, data)));
        }
    });
    for &x in &wrapped {
        // Two closures over one value have a rule of their own (`loop_captures`).
        if captured.iter().filter(|c| **c == x).count() == 1
            && !vars.is_argument(x)
            && matches!(vars.tp(x).base(), Type::Reference(..) | Type::Vector(..))
        {
            in_lists(code, x, vars, data);
        }
    }
}

/// The second names of a body, and the locals that view what one of them names (`for e in p`):
/// each only ever stands beside the local the store came from.
pub(crate) fn second_names(code: &Value, vars: &Function, data: &Data) -> HashSet<u16> {
    let alias = data.def_nr("OpRefAlias");
    let mut out = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n
            && vars.is_skip_free(*v)
            && matches!(rhs.unspan(), Value::Call(d, args) if *d == alias
                && matches!(args.as_slice(), [a] if matches!(a.unspan(), Value::Var(x)
                    if vars.name(*x) == vars.name(*v))))
        {
            out.insert(*v);
        }
    });
    loop {
        let known = out.len();
        for v in 0..if known == 0 { 0 } else { vars.count() } {
            let of = vars.tp(v).depend();
            if !of.is_empty() && of.iter().all(|o| out.contains(o)) {
                out.insert(v);
            }
        }
        if out.len() == known {
            return out;
        }
    }
}

/// The local the statement `o` of a build writes into its record.
fn capture(o: &Value, data: &Data) -> Option<u16> {
    match o.unspan() {
        Value::Call(d, args) if *d == data.def_nr("OpSetDbRef") => match args.get(2)?.unspan() {
            Value::Var(x) => Some(*x),
            _ => None,
        },
        _ => None,
    }
}

/// The locals captured by a closure a loop builds and gives to a call that wraps it, by the name
/// it was bound to or written inside the call.
fn wrapped_builds(code: &Value, data: &Data) -> Vec<u16> {
    let (mut names, mut out) = (HashSet::default(), Vec::new());
    let mut takes = |b: &Value| {
        if let Value::Block(b) = b.unspan()
            && b.name == BUILD
        {
            out.extend(b.operators.iter().filter_map(|o| capture(o, data)));
        }
    };
    let in_loops = |f: &mut dyn FnMut(&Value)| {
        code.walk(&mut |l| {
            if let Value::Loop(b) = l {
                b.operators.iter().for_each(|o| o.walk(&mut |n| f(n)));
            }
        });
    };
    in_loops(&mut |n| {
        names.extend(crate::variants::by_value::handed_locals(n));
        if let Value::Call(g, args) = n {
            for p in super::wrapped_builds::wrapped_params(data, *g) {
                match args.get(p) {
                    Some(a) if matches!(a.unspan(), Value::Var(_)) => {
                        if let Value::Var(f) = a.unspan() {
                            names.insert(*f);
                        }
                    }
                    Some(a) => takes(a),
                    None => {}
                }
            }
        }
    });
    in_loops(&mut |n| {
        if let Value::Set(f, rhs) = n
            && names.contains(f)
        {
            takes(rhs);
        }
    });
    out.sort_unstable();
    out.dedup();
    out
}

fn mentions(n: &Value, x: u16) -> bool {
    n.any_node(&mut |c| c.names_var_here(x))
}

fn builds_over(n: &Value, x: u16, data: &Data) -> bool {
    n.any_node(&mut |c| {
        matches!(c, Value::Block(b) if b.name == BUILD
            && b.operators.iter().any(|o| capture(o, data) == Some(x)))
    })
}

/// In the list of a pass that makes `x` and holds the build over it, read `x` by the second name
/// from the statement of the build on.
fn in_lists(n: &mut Value, x: u16, vars: &mut Function, data: &Data) -> bool {
    let ops = match n.unspan_mut() {
        Value::Block(b) | Value::Loop(b) if b.name != BUILD => &mut b.operators,
        Value::Insert(ops) => ops,
        other => {
            let mut done = false;
            other.for_each_child_mut(&mut |c| done = done || in_lists(c, x, vars, data));
            return done;
        }
    };
    let Some(at) = ops.iter().position(|o| builds_over(o, x, data)) else {
        return false;
    };
    if !ops[..at].iter().any(|o| mentions(o, x)) {
        return in_lists(&mut ops[at], x, vars, data);
    }
    let Some(pass) = Pass::of(&ops[..at], &ops[at..], x, vars, data) else {
        return false;
    };
    let mut read = false;
    if !ops[at..].iter().all(|o| pass.places_only(o, &mut read)) || !read {
        return false;
    }
    let tp = vars.tp(x).base().without_deps();
    let first = vars.add_temp_var(vars.name(x).to_string().as_str(), &tp);
    let view = vars.copy_variable(first);
    // The record of the closure releases the store.  The closure reads what is written to it.
    vars.set_skip_free(view);
    vars.set_captured(view);
    for o in &mut ops[at..] {
        rename(o, x, view);
    }
    // What was read from `x` came through the second name.
    let bound = binds(&ops[at..]);
    for v in 0..vars.count() {
        if bound.contains(&v) && v != view && vars.tp(v).depend().contains(&x) {
            let mut tp = vars.tp(v).clone();
            tp.renumber_frame_deps(x, view);
            vars.set_type(v, tp);
        }
    }
    let alias = Value::Call(data.def_nr("OpRefAlias"), vec![Value::Var(x)]);
    ops.insert(at, v_set(view, alias));
    true
}

/// The locals `ops` give a value.
fn binds(ops: &[Value]) -> HashSet<u16> {
    let mut out = HashSet::default();
    for o in ops {
        o.walk(&mut |n| {
            if let Value::Set(v, rhs) = n
                && !matches!(rhs.unspan(), Value::Null)
            {
                out.insert(*v);
            }
        });
    }
    out
}

/// What a pass does with a captured value from the build of its closure on.
struct Pass<'a> {
    x: u16,
    /// `x` and the locals bound to it or to a place in it.
    names: HashSet<u16>,
    /// The operators that answer a place in their first argument.
    places: HashSet<u32>,
    data: &'a Data,
}

impl<'a> Pass<'a> {
    /// `None` where a local bound to `x` or a place in it is there `before`, or is an argument:
    /// that name may be read when the pass is over.
    fn of(
        before: &[Value],
        after: &[Value],
        x: u16,
        vars: &Function,
        data: &'a Data,
    ) -> Option<Self> {
        let mut places = crate::op_sets::projection_ops(data);
        // This one reads a reference to any store out of a record.
        places.remove(&data.def_nr("OpGetDbRef"));
        places.extend([data.def_nr("OpNewRecord"), data.def_nr("OpInsertVector")]);
        let mut pass = Pass {
            x,
            names: std::iter::once(x).collect(),
            places,
            data,
        };
        loop {
            let mut more: Vec<u16> = Vec::new();
            for o in after {
                o.walk(&mut |n| {
                    if let Value::Set(v, rhs) = n
                        && !pass.names.contains(v)
                        && pass.is_place(rhs)
                    {
                        more.push(*v);
                    }
                });
            }
            if more.is_empty() {
                break;
            }
            pass.names.extend(more);
        }
        pass.names
            .iter()
            .all(|v| {
                *v == x
                    || !vars.is_argument(*v)
                        && !vars.is_captured(*v)
                        && !before.iter().any(|o| mentions(o, *v))
            })
            .then_some(pass)
    }

    /// Does `n` use what the names hold, but for the capture of `x`, only for a place a value
    /// without a store is read from or written to, or for another of the names?  `read` says
    /// whether it does.  An answer or a name from outside the pass may outlive it: no.
    fn places_only(&self, n: &Value, read: &mut bool) -> bool {
        match n.unspan() {
            Value::Block(b) if b.name == BUILD => true,
            Value::Set(v, rhs) if self.names.contains(v) && *v != self.x => {
                if self.is_place(rhs) {
                    *read = true;
                    return true;
                }
                self.places_only(rhs, read)
            }
            Value::Call(d, args) => {
                let places: Vec<usize> = (0..args.len())
                    .filter(|&i| self.is_place(&args[i]))
                    .collect();
                if !places.is_empty() {
                    if !keeps_nothing(*d, &places, self.data) {
                        return false;
                    }
                    *read = true;
                }
                args.iter().enumerate().all(|(i, a)| {
                    places.contains(&i) || self.lent(*d, i, a, read) || self.places_only(a, read)
                })
            }
            other => {
                let mut all = !other
                    .var_named_here()
                    .is_some_and(|v| self.names.contains(&v));
                other.for_each_child(&mut |c| all = all && self.places_only(c, read));
                all
            }
        }
    }

    /// Is argument `i` of a call of `d` a `&` to one of the names, whose function only reads and
    /// writes places in it?  One that gives the parameter another value would give it to the
    /// second name alone.
    fn lent(&self, d: u32, i: usize, arg: &Value, read: &mut bool) -> bool {
        let Value::Call(op, of) = arg.unspan() else {
            return false;
        };
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        if *op != self.data.def_nr("OpCreateStack")
            || !matches!(of.first().map(Value::unspan), Some(Value::Var(v)) if self.names.contains(v))
            || def.is_operator()
        {
            return false;
        }
        let Some(attr) = def.attributes().get(i) else {
            return false;
        };
        let param = def_body.variables.var(attr.var_name());
        let inside = Pass {
            x: param,
            names: std::iter::once(param).collect(),
            places: self.places.clone(),
            data: self.data,
        };
        let only = param != u16::MAX
            && matches!(def_body.code.unspan(), Value::Block(_))
            && inside.places_only(&def_body.code, &mut false);
        *read |= only;
        only
    }

    /// One of the names, or a field or an element of what it holds: `p[0]!` is a block that names
    /// the element and tests it first.
    fn is_place(&self, n: &Value) -> bool {
        match n.unspan() {
            Value::Var(v) => self.names.contains(v),
            Value::Call(d, args) if self.places.contains(d) => {
                args.first().is_some_and(|a| self.is_place(a))
            }
            // A function that answers the argument itself, or a place in it.
            Value::Call(d, args) if !self.data.def(*d).is_operator() => {
                let of = self.data.def(*d).returned().depend();
                let handed = |i: usize| {
                    u16::try_from(i).is_ok_and(|at| of.contains(&at)) && self.is_place(&args[i])
                };
                (0..args.len()).any(handed)
                    && takes_no_second_name(*d, self.data)
                    && args
                        .iter()
                        .enumerate()
                        .all(|(i, a)| handed(i) || self.places_only(a, &mut false))
            }
            Value::Block(b) => {
                let Some((last, ahead)) = b.operators.split_last() else {
                    return false;
                };
                // The name inside the block is bound to a place, or is known already.
                let bound = |v: u16| {
                    ahead.iter().any(|o| {
                        matches!(o.unspan(), Value::Set(w, rhs) if *w == v && self.is_place(rhs))
                    })
                };
                (self.is_place(last) || matches!(last.unspan(), Value::Var(v) if bound(*v)))
                    && ahead.iter().all(|o| self.places_only(o, &mut false))
            }
            _ => false,
        }
    }
}

/// A call that keeps nothing of the store it is handed: an operator on a plain value at a place,
/// one that writes a value as text, or a function whose answer is none of the arguments `at` and
/// that is given no closure and no `&` it could leave a second name in.
fn keeps_nothing(d: u32, at: &[usize], data: &Data) -> bool {
    let def = data.def(d);
    let name = def.name();
    let plain = matches!(
        def.returned().base(),
        Type::Integer(..)
            | Type::Float
            | Type::Single
            | Type::Boolean
            | Type::Character
            | Type::Text(_)
    );
    if def.is_operator() {
        return (name.starts_with("OpGet") || name.starts_with("OpLength")) && plain
            || name.starts_with("OpSet") && name != "OpSetDbRef"
            || name.starts_with("OpPush")
            || matches!(
                name,
                "OpFormatDatabase"
                    | "OpFormatStackDatabase"
                    | "OpVectorIsNull"
                    | "OpRefIsNull"
                    | "OpConvBoolFromRef"
                    | "OpPreAllocVector"
                    | "OpReserveVector"
                    | "OpClearVector"
                    | "OpRemoveVector"
                    | "OpAppendVector"
                    | "OpPrependVector"
                    | "OpFinishRecord"
                    | "OpCopyRecord"
            );
    }
    let of = def.returned().depend();
    at.iter()
        .all(|i| plain || !of.iter().any(|a| usize::from(*a) == *i))
        && !matches!(def.returned().base(), Type::Function(..))
        && takes_no_second_name(d, data)
}

/// Has the function no parameter it could leave a second name of another argument in?
fn takes_no_second_name(d: u32, data: &Data) -> bool {
    !data.def(d).attributes().iter().any(|a| {
        !a.hidden
            && (matches!(a.typedef.base(), Type::Function(..))
                || matches!(a.typedef.base(), Type::RefVar(t) if !matches!(t.base(), Type::Text(_))))
    })
}

fn rename(n: &mut Value, from: u16, to: u16) {
    match n.unspan_mut() {
        Value::Block(b) if b.name == BUILD => {}
        Value::Var(x) if *x == from => *x = to,
        other => other.for_each_child_mut(&mut |c| rename(c, from, to)),
    }
}
