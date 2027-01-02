// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `@FR-R-CopyView`'s clause for a value another name holds: `t = f(a)` where what `f` answers
//! lies in `a`, and `t = a` of a record or a struct-enum.
//!
//! Both COPY (`@FR-B-Copy`, `@FR-O-Move`).  Where `t` is only read, and nothing from the bind to
//! its last read writes, moves or releases a record it could lie in, the copy cannot be told from
//! the place itself, and `t` names the place.  The two questions are `(R-LentAnswer)`'s, asked by
//! its functions: what reads `t` (at any depth, a list walked and a payload bound included), and
//! what disturbs a record of its type.
//!
//! Where the answer of a call lies is a fact of the callee (`never_mints`, in its header for a
//! function of another file): on every path a place in an argument.  A function that on some path
//! answers a store it made keeps the copy, since its caller must release that one and not the
//! other, and so does one whose answer nothing names.
//!
//! Decided when every body of the program is settled, with the releases in place: those of `t` go
//! with the copy.  `LOFT_NO_COPY_VIEW=1` keeps every copy.

use std::collections::HashSet;

use super::told_copies::{ToldCopies, told_by_value};
use super::{Reach, record_of, strip};
use crate::data::{Data, DefType, Deps, Type, Value};
use crate::lent_answer::{
    Ground, Uses, buffer_at, calls_handed, disturbs, hidden_parameters, hook_reaches, kept_by,
    live_range, place_root, views_of,
};
use crate::use_analysis::never_mints;
use crate::variables::Function;

/// The refusal of a bind that is not of this rule's shape, which no log names.
const NO_MATCH: &str = "";

/// One admitted bind: `t`, the record it holds, and the locals whose records it may lie in.
struct Held {
    t: u16,
    record: u32,
    roots: Vec<u16>,
}

/// Make every admitted bind of `fresh`, the functions the scope pass is checking, a view.
pub fn rewrite_program(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::copy_view_enabled() {
        return;
    }
    let frees = crate::const_fn::free_ops(data);
    let mut tells = ToldCopies::default();
    for &d_nr in fresh {
        if data.def_type(d_nr) != DefType::Function {
            continue;
        }
        // A view taken out of `t` is asked first: `t` is only read once it is one.
        let mut said: HashSet<u16> = HashSet::new();
        while let Some(held) = next_view(data, d_nr, &frees, &mut tells, &mut said) {
            name_the_place(data, d_nr, &held, &frees);
        }
    }
}

/// The first bind of `d_nr` that may be a view.  `said`: the locals whose refusal is noted.
fn next_view(
    data: &Data,
    d_nr: u32,
    frees: &[u32],
    tells: &mut ToldCopies,
    said: &mut HashSet<u16>,
) -> Option<Held> {
    let vars = data.body(d_nr).variables();
    let code = data.body(d_nr).code();
    let mut binds: Vec<(u16, &Value)> = Vec::new();
    let mut again: HashSet<u16> = HashSet::new();
    code.walk(&mut |n| {
        if let Value::Set(t, rhs) = n
            && !matches!(rhs.unspan(), Value::Null)
            && owned_value(vars, *t).is_some()
        {
            if binds.iter().any(|(x, _)| x == t) {
                again.insert(*t);
            }
            binds.push((*t, rhs));
        }
    });
    let name = data.def(d_nr).name();
    for (t, rhs) in binds.into_iter().rev() {
        if again.contains(&t) || !matches!(rhs.unspan(), Value::Var(_) | Value::Call(..)) {
            continue;
        }
        match admit(data, d_nr, t, rhs, frees, tells) {
            Ok(held) => {
                crate::rewrite_census::fired("R-CopyView", 1);
                if crate::keys::trace_copy_view() {
                    eprintln!(
                        "[copy-view] fn={name} local={} VIEWS what another name holds",
                        vars.name(t)
                    );
                }
                return Some(held);
            }
            Err(why) if why != NO_MATCH && said.insert(t) => {
                crate::rewrite_census::declined_in("R-CopyView", name, vars.name(t), why);
                if crate::keys::trace_copy_view() {
                    eprintln!(
                        "[copy-view] fn={name} local={} keeps its copy of a held value: {why}",
                        vars.name(t)
                    );
                }
            }
            Err(_) => {}
        }
    }
    None
}

/// The record or struct-enum a local owns: no dep, so its store is its own.
fn owned_value(vars: &Function, v: u16) -> Option<u32> {
    let (d, deps) = value_of(vars.tp(v))?;
    (deps.is_empty() && !vars.is_argument(v) && !vars.is_captured(v)).then_some(d)
}

/// The definition of a record or struct-enum type, with its deps.  An absent value of a nullable one
/// is a name without a record, and the place it is read from answers the same one.
fn value_of(tp: &Type) -> Option<(u32, &[u16])> {
    match tp.peel_optional().0 {
        Type::Enum(d, true, deps) => Some((*d, deps.as_slice())),
        base => record_of(base),
    }
}

fn admit(
    data: &Data,
    d_nr: u32,
    t: u16,
    rhs: &Value,
    frees: &[u32],
    tells: &mut ToldCopies,
) -> Result<Held, &'static str> {
    let vars = data.body(d_nr).variables();
    let rd = owned_value(vars, t).ok_or("it owns no record")?;
    // A stored reference leads to a record in a store no root names.
    let refers = |v: u16| crate::data::type_holds_stored_ref(data, vars.tp(v));
    if refers(t) {
        return Err("a stored reference may lead to it");
    }
    let (roots, buffer) = match rhs.unspan() {
        Value::Var(a) => (vec![same_value(data, vars, rd, *a)?], u16::MAX),
        _ => places_of(data, d_nr, rd, rhs)?,
    };
    if roots.iter().any(|r| refers(*r)) {
        return Err("a stored reference may lead to it");
    }
    let reach = Reach::new(data, rd);
    if hook_reaches(data, &reach) {
        return Err("a drop hook may write it");
    }
    told_by_value(data, vars.tp(t), rd)?;
    let mut code = data.body(d_nr).code().clone();
    strip(&mut code, &HashSet::from([t]), frees);
    let views = views_of(vars, t)?;
    let uses = Uses {
        data,
        views: &views,
    };
    if !uses.reads(&code, false) {
        return Err("used other than by reading");
    }
    tells.told_by_identity(data, d_nr, &views, rd)?;
    let range = live_range(&code, &views, t, &uses).ok_or("read outside the block of its bind")?;
    let kept = kept_by(vars, &roots);
    let ground = Ground {
        data,
        code: &code,
        vars,
        reach,
        views: &views,
        kept: &kept,
        buffers: hidden_parameters(data, d_nr),
    };
    for s in range {
        disturbs(s, &ground, buffer)?;
    }
    Ok(Held {
        t,
        record: rd,
        roots,
    })
}

/// `t = a`: the name whose value is copied.
fn same_value(data: &Data, vars: &Function, rd: u32, a: u16) -> Result<u16, &'static str> {
    if value_of(vars.tp(a)).map(|(d, _)| d) != Some(rd) {
        return Err("its source is no plain value of its type");
    }
    if vars.is_loop_step_view(a) {
        return Err("its source is the step of a walk");
    }
    // A small record parameter may cross the call as its fields (`@FR-R-ValueRecord`), and a copy
    // of it is free there; a view would need the store that saves.
    if vars.is_argument(a) && fields_to_carry(data, rd, true, TUPLE_FIELDS) {
        return Err("its source may travel as a tuple (R-ValueRecord)");
    }
    Ok(a)
}

/// The most fields a record crosses a call with as a tuple (`@FR-R-ValueRecord`).
const TUPLE_FIELDS: usize = 8;

/// May record `rd` cross a call as at most `most` values: numbers and booleans, its own lists
/// (`top`), and the same of the records inside it?  A question of cost alone: a yes where the
/// parameter keeps its store leaves one copy.
fn fields_to_carry(data: &Data, rd: u32, top: bool, most: usize) -> bool {
    fn left_after(data: &Data, rd: u32, top: bool, left: usize) -> Option<usize> {
        let fields = data.def(rd).attributes();
        fields
            .iter()
            .try_fold(left, |left, a| match a.typedef.base() {
                Type::Integer(_) | Type::Float | Type::Single | Type::Boolean => {
                    left.checked_sub(1)
                }
                Type::Vector(_, _) if top => left.checked_sub(1),
                // A record inside it is no value of the tuple, its fields are.
                _ => left_after(data, record_of(&a.typedef)?.0, false, left),
            })
    }
    left_after(data, rd, top, most).is_some()
}

/// `t = f(…)`: the locals whose records the answer may lie in, and the buffer the call is handed.
fn places_of(
    data: &Data,
    d_nr: u32,
    rd: u32,
    call: &Value,
) -> Result<(Vec<u16>, u16), &'static str> {
    let vars = data.body(d_nr).variables();
    let Value::Call(f, args) = call.unspan() else {
        return Err(NO_MATCH);
    };
    let def = data.def(*f);
    if !data.loft_defined(*f) || def.is_operator() || def.returned_ref {
        return Err(NO_MATCH);
    }
    if value_of(def.returned()).map(|(d, _)| d) != Some(rd) {
        return Err("the answer is no plain value of its type");
    }
    // Not the return type's deps: a callee that hands on what another function answered of a part
    // (`same(part(h))`) names `h` there, and answers a copy it made.
    if !never_mints(data, *f) {
        return Err("the call may answer a value it made");
    }
    let at = buffer_at(data, *f);
    let buffer = match at.and_then(|i| args.get(i)).map(Value::unspan) {
        None => u16::MAX,
        Some(Value::Var(b)) if !vars.is_argument(*b) => *b,
        Some(_) => return Err("the answer goes into another value"),
    };
    if buffer != u16::MAX && calls_handed(data.body(d_nr).code(), buffer) != 1 {
        return Err("the buffer is handed to more than one call");
    }
    let mut roots = Vec::new();
    for p in def.returned().depend() {
        let p = usize::from(p);
        let root = if at == Some(p) {
            buffer
        } else {
            args.get(p)
                .and_then(|a| place_root(a, data))
                .ok_or("an argument is a value made for the call")?
        };
        if matches!(vars.tp(root).base(), Type::RefVar(_)) {
            return Err("an argument is reached through a `&` parameter");
        }
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    if roots.is_empty() {
        return Err("nothing says where the answer lies");
    }
    Ok((roots, buffer))
}

/// `held`'s local names the place: its bind projects it, its releases go and its deps say where.
fn name_the_place(data: &mut Data, d_nr: u32, held: &Held, frees: &[u32]) {
    let get_field = data.def_nr("OpGetField");
    let tp_nr = i32::from(data.def(held.record).known_type());
    let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
    fn project(n: &mut Value, t: u16, get_field: u32, tp_nr: i32) {
        if let Value::Set(x, rhs) = n.unspan_mut()
            && *x == t
            && !matches!(rhs.unspan(), Value::Null)
        {
            let place = std::mem::replace(&mut **rhs, Value::Null);
            **rhs = Value::Call(get_field, vec![place, Value::Int(0), Value::Int(tp_nr)]);
            return;
        }
        n.for_each_child_mut(&mut |c| project(c, t, get_field, tp_nr));
    }
    project(&mut code, held.t, get_field, tp_nr);
    strip(&mut code, &HashSet::from([held.t]), frees);
    data.bodies[d_nr as usize].code = code;
    let vars = &mut data.bodies[d_nr as usize].variables;
    let tp = vars.tp(held.t).with_deps(&Deps::frame(held.roots.clone()));
    vars.set_type(held.t, tp);
}
