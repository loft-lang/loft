// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn`, `@FR-B-Copy` — a captured vector copied out of its container has a backing
//! local, as a captured literal has.
//!
//! `vars = o.f.items; g = fn(n) { vars[n] }; o.f.items += [x]` copies the elements where the bind
//! stands.  The record of `g` takes over the store its capture names, and every release the frame
//! places around it (a build only some paths reach, one in a loop, an exit ahead of it) is decided
//! by the backing the local borrows.  A copy made in a buffer the local does not name was released
//! by the frame and again by the record.  So the copy is written here as the literal is, ahead of
//! every analysis that reads backings:
//!
//! `OpDatabase(__vdb_N); vars = __vdb_N.0; vars += o.f.items`.

use super::disturbance::{
    Disturbance, DisturbedParams, disturbance_site, disturbance_via, report_materialised_view,
};
use super::view_walk::collect_views_to_materialise;
use crate::data::{Data, Deps, Type, Value};
use crate::database::Stores;
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// Write the copy of each captured vector view the body disturbs in a backing of its own.
pub(super) fn own_backing_per_copy(
    d_nr: u32,
    code: &mut Value,
    vars: &mut Function,
    data: &Data,
    database: &mut Stores,
    disturbed: Option<&DisturbedParams>,
) {
    if !crate::keys::captured_copy_backing() {
        return;
    }
    let asked = |v: u16| {
        vars.is_captured(v)
            && matches!(vars.tp(v).base(), Type::Vector(_, _))
            && !vars.tp(v).depend().is_empty()
            && !vars.is_argument(v)
            && !vars.is_compiler_generated(v)
            // Its elements stay their container's, whose hook runs for them.
            && !data.type_owns_droppable_anywhere(vars.tp(v))
    };
    if !(0..vars.count()).any(asked) {
        return;
    }
    let (mut views, _) = collect_views_to_materialise(code, vars, data, d_nr, database, disturbed);
    views.retain(|v, _| asked(*v));
    if views.is_empty() {
        return;
    }
    let (mut told, mut minted): (Vec<u16>, Vec<u16>) = (Vec::new(), Vec::new());
    Copies {
        vars,
        data,
        database,
        views: &views,
        told: &mut told,
        minted: &mut minted,
    }
    .walk(code);
    if told.is_empty() {
        return;
    }
    // Null from the entry on, as every backing the parser makes is.
    if let Value::Block(bl) = code.unspan_mut() {
        for &w in minted.iter().rev() {
            bl.operators.insert(0, Value::Set(w, Box::new(Value::Null)));
        }
    }
    let written = crate::use_analysis::written_through_locals(code, data);
    for v in told {
        let cause = &views[&v];
        let via = disturbance_via(data, cause);
        report_materialised_view(
            data,
            cause.reported_cause(),
            vars.name(v),
            vars.name(cause.container),
            &data.def(d_nr).original_name(),
            via.as_deref(),
            disturbance_site(data, d_nr, cause),
            written.contains(&v),
            vars.var_source(v),
            vars.was_loop_var(v),
        );
    }
}

struct Copies<'a> {
    vars: &'a mut Function,
    data: &'a Data,
    database: &'a mut Stores,
    views: &'a HashMap<u16, Disturbance>,
    /// The locals a copy was written for, in the order of the text.
    told: &'a mut Vec<u16>,
    /// The backings made.
    minted: &'a mut Vec<u16>,
}

impl Copies<'_> {
    fn walk(&mut self, n: &mut Value) {
        if let Value::Set(v, rhs) = n.unspan_mut()
            && let v = *v
            && self.views.contains_key(&v)
            && let Some(copy) = self.copy(v, rhs)
        {
            *n.unspan_mut() = copy;
            if !self.told.contains(&v) {
                self.told.push(v);
            }
            return;
        }
        n.unspan_mut().for_each_child_mut(&mut |c| self.walk(c));
    }

    /// The statement that builds `v` a store and copies the elements of the place `rhs` into it;
    /// `None` for a value that is no place in a local container.
    ///
    /// A bind that reads `v` itself (`vars = vars[0]!.kids`) copies twice: its source may lie in
    /// the very store the bind builds anew, in a loop, so it is read out first.
    fn copy(&mut self, v: u16, rhs: &Value) -> Option<Value> {
        let container = crate::use_analysis::projection_container_var(self.data, rhs)?;
        if matches!(rhs.unspan(), Value::Var(_)) {
            return None;
        }
        let nullable = matches!(self.vars.tp(v), Type::Optional(_));
        let Type::Vector(elem, _) = self.vars.tp(v).base().without_deps() else {
            return None;
        };
        let wrapper = self.data.def_nr(&self.data.vector_wrapper_name(&elem));
        if wrapper == u32::MAX {
            return None;
        }
        let store = self.data.def(wrapper).known_type();
        let slot = self.data.collection_def_nr(&elem);
        if store == u16::MAX || slot == u32::MAX {
            return None;
        }
        let row = self.data.vector_element_type(&elem, self.database)?;
        let record = Type::Reference(wrapper, Deps::none());
        let w = self.vars.vector_backing(&record);
        self.minted.push(w);
        // What the bind viewed it no longer does; another bind's backing stays.
        let mut deps = self.vars.tp(v).depend();
        deps.retain(|d| *d != container && self.vars.label(*d).starts_with("__vdb_"));
        deps.push(w);
        let tp = self.vars.tp(v).with_deps(&Deps::frame(deps));
        self.vars.set_type(v, tp);
        let known = |t: u16| Value::Int(i32::from(t));
        let call = |op: &str, args: Vec<Value>| Value::Call(self.data.def_nr(op), args);
        // A nullable vector's null is carried along.
        let fill = if nullable {
            "OpReplaceVector"
        } else {
            "OpAppendVector"
        };
        let held = known(self.data.def(slot).known_type());
        let elements = |b: u16| {
            let of = vec![Value::Var(b), Value::Int(0), held.clone()];
            call("OpGetField", of)
        };
        let empty = |b: u16| {
            let of = vec![Value::Var(b), Value::Int(0), Value::Int(0)];
            call("OpSetInt4", of)
        };
        let built = |b: u16| call("OpDatabase", vec![Value::Var(b), known(store)]);
        let mut ops = Vec::new();
        let mut source = rhs.clone();
        if rhs.reads_var(v) {
            let ahead = self.vars.vector_backing(&record);
            self.minted.push(ahead);
            ops.push(built(ahead));
            ops.push(empty(ahead));
            ops.push(call(fill, vec![elements(ahead), source, known(row)]));
            source = elements(ahead);
        }
        ops.push(built(w));
        ops.push(Value::Set(v, Box::new(elements(w))));
        ops.push(empty(w));
        ops.push(call(fill, vec![Value::Var(v), source, known(row)]));
        Some(Value::Insert(ops))
    }
}
