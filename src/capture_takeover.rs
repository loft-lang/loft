// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `@FR-L-CapOwn`, @C180 — a closure that outlives the owner of a parameter it captured takes
//! that store over.
//!
//! `fn mk(p: const P) -> fn() -> integer { fn() -> integer { p.x } }` shares the caller's
//! record (`(L-CapHeap)`): the closure record's slot for `p` only borrows it, so its cascade
//! never releases it.  Where the closure outlives the argument's owner — kept in a local of an
//! outer scope (`if i == 1 { f = g; }` in a loop), or returned — the owner's release freed the
//! store the closure still read, or (a loop record reused in place, `(R-LoopRecord)`) the next
//! pass wrote over it (loft#2747).
//!
//! So at each release of an owner `O` handed to such a factory, and at the end of each pass of
//! a loop that re-mints `O`, every fn-ref local `H` assigned before that point is asked, at
//! run time, whether it holds the factory's lambda (`FnRefDnr(H)`) whose `p` slot names
//! `O`'s store with its owner slot (`p__own`, `Parser::add_capture_owner_slots`) still empty.
//! Where it does, the store moves to the owner slot — the record's cascade releases it, once —
//! and `O`'s release is skipped where a holder's owner slot names its store.  A compiler temp a
//! loop re-mints in place each pass (`OpDatabase` reuses the store the slot names) is asked
//! the same before each mint, and reset to null where a closure took it — a null written into
//! a compiler temp releases nothing (`bind_lowering`'s `null_reset_of_temp`) — so the mint
//! makes a fresh store instead of writing over the one the closure owns.  Sharing is unchanged up to that point: a write through `O` after `f = g` in
//! the same pass is still seen inside the closure.
//!
//! Decided on the settled IR, after the scope pass placed the frees.  A holder assigned only
//! inside a branch is not asked (it does not dominate the release); a fn field cannot hold a
//! factory's answer (only an inline lambda literal can be stored there).
//! `LOFT_NO_CAPTURE_TAKEOVER=1` leaves every release as the scope pass placed it.

use crate::data::{Data, DefType, DepEntry, Type, Value, v_block, v_if, v_set};

/// A factory's captured parameter: the lambda it answers, the parameter's index, and the
/// positions of the capture slot and its owner slot in the lambda's closure record.
#[derive(Clone, Copy)]
struct Capture {
    lambda: u32,
    param: usize,
    slot: u16,
    own: u16,
}

struct Ops {
    free_ref: u32,
    fn_ref_closure: u32,
    eq_int: u32,
    conv_bool_ref: u32,
    ref_is_null: u32,
    store_live: u32,
    distinct: u32,
    get_dbref: u32,
    set_dbref: u32,
    null_ref: u32,
    database: u32,
}

/// Rewrite every release of an owner a factory call borrowed in `d_nr`.
pub fn rewrite(data: &mut Data, database: &crate::database::Stores, d_nr: u32) {
    if data.def_type(d_nr) != DefType::Function
        || crate::env_once!(std::env::var_os("LOFT_NO_CAPTURE_TAKEOVER").is_some())
    {
        return;
    }
    let owners = owners(data, database, d_nr);
    if owners.is_empty() {
        return;
    }
    let ops = Ops {
        free_ref: data.def_nr("OpFreeRef"),
        fn_ref_closure: data.def_nr("OpFnRefClosure"),
        eq_int: data.def_nr("OpEqInt"),
        conv_bool_ref: data.def_nr("OpConvBoolFromRef"),
        ref_is_null: data.def_nr("OpRefIsNull"),
        store_live: data.def_nr("OpStoreLive"),
        distinct: data.def_nr("OpDistinctStore"),
        get_dbref: data.def_nr("OpGetDbRef"),
        set_dbref: data.def_nr("OpSetDbRef"),
        null_ref: data.def_nr("OpNullRefSentinel"),
        database: data.def_nr("OpDatabase"),
    };
    let mut code = std::mem::replace(&mut data.definitions[d_nr as usize].code, Value::Null);
    let cx = Cx {
        data,
        d_nr,
        ops: &ops,
        owners: &owners,
    };
    let mut held = Vec::new();
    cx.visit(&mut code, &mut held);
    data.definitions[d_nr as usize].code = code;
}

/// The owners in `d_nr` handed to a factory's captured parameter, each with the captures that
/// may hold it: a local of this frame (a parameter is the caller's question), named directly
/// or as the tail of the literal block that built it.
fn owners(data: &Data, database: &crate::database::Stores, d_nr: u32) -> Vec<(u16, Vec<Capture>)> {
    let vars = &data.def(d_nr).variables;
    let mut out: Vec<(u16, Vec<Capture>)> = Vec::new();
    data.def(d_nr).code.any_node(&mut |n| {
        if let Value::Call(f, args) = n.unspan() {
            for c in factory_captures(data, database, *f) {
                if let Some(o) = args.get(c.param).and_then(owner_of)
                    && o < vars.count()
                    && !vars.is_argument(o)
                    && matches!(vars.tp(o).base(), Type::Reference(..))
                {
                    match out.iter_mut().find(|(v, _)| *v == o) {
                        Some((_, caps)) => {
                            if !caps
                                .iter()
                                .any(|k| k.lambda == c.lambda && k.slot == c.slot)
                            {
                                caps.push(c);
                            }
                        }
                        None => out.push((o, vec![c])),
                    }
                }
            }
        }
        false
    });
    out
}

/// The local an argument names: a variable, or the tail of the block that built it.
fn owner_of(arg: &Value) -> Option<u16> {
    match arg.unspan() {
        Value::Var(v) => Some(*v),
        Value::Block(b) => b.operators.last().and_then(owner_of),
        _ => None,
    }
}

/// The parameters of `f` its answered closure captures with an owner slot (`p` beside
/// `p__own` in the closure record its callee-frame note names): what a call's answer holds of
/// its arguments, for the store records.
pub(crate) fn captured_params(data: &Data, f: u32) -> Vec<usize> {
    if f as usize >= data.definitions.len() {
        return Vec::new();
    }
    let def = data.def(f);
    if !def.is_loft_defined() || matches!(def.code.unspan(), Value::Null) {
        return Vec::new();
    }
    let Type::Function(_, _, deps, _) = def.returned().base() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in deps.entries() {
        let DepEntry::CalleeFrame(w) = e else {
            continue;
        };
        if w >= def.variables.count() {
            continue;
        }
        let Type::Reference(record, _) = def.variables.tp(w).base() else {
            continue;
        };
        for (param, a) in def.attributes().iter().enumerate() {
            if !a.hidden
                && data.attr(*record, &a.name) != usize::MAX
                && data.attr(*record, &format!("{}__own", a.name)) != usize::MAX
                && !out.contains(&param)
            {
                out.push(param);
            }
        }
    }
    out
}

/// The parameters of `f` its answered closure captures with an owner slot: `f` answers the
/// lambda whose closure record its callee-frame note names (`Deps::callee_frame1`).
fn factory_captures(data: &Data, database: &crate::database::Stores, f: u32) -> Vec<Capture> {
    if f as usize >= data.definitions.len() {
        return Vec::new();
    }
    let def = data.def(f);
    if !def.is_loft_defined() || matches!(def.code.unspan(), Value::Null) {
        return Vec::new();
    }
    let Type::Function(_, _, deps, _) = def.returned().base() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in deps.entries() {
        let DepEntry::CalleeFrame(w) = e else {
            continue;
        };
        if w >= def.variables.count() {
            continue;
        }
        let Type::Reference(record, _) = def.variables.tp(w).base() else {
            continue;
        };
        let record = *record;
        let Some(lambda) =
            (0..data.definitions()).find(|&l| data.def(l).closure_record() == record)
        else {
            continue;
        };
        let kt = data.def(record).known_type();
        if kt == u16::MAX {
            continue;
        }
        for (param, a) in def.attributes().iter().enumerate() {
            if a.hidden || data.attr(record, &a.name) == usize::MAX {
                continue;
            }
            let own_name = format!("{}__own", a.name);
            if data.attr(record, &own_name) == usize::MAX {
                continue;
            }
            let (slot, own) = (
                database.position(kt, &a.name),
                database.position(kt, &own_name),
            );
            if slot != u16::MAX && own != u16::MAX {
                out.push(Capture {
                    lambda,
                    param,
                    slot,
                    own,
                });
            }
        }
    }
    out
}

struct Cx<'a> {
    data: &'a Data,
    d_nr: u32,
    ops: &'a Ops,
    owners: &'a [(u16, Vec<Capture>)],
}

impl Cx<'_> {
    fn is_fn_var(&self, v: u16) -> bool {
        let vars = &self.data.def(self.d_nr).variables;
        v < vars.count() && matches!(vars.tp(v).base(), Type::Function(..))
    }

    /// Walk `node`; `held` is the fn-ref locals assigned at a point that dominates it.
    fn visit(&self, node: &mut Value, held: &mut Vec<u16>) {
        self.visit_in(node, held, false);
    }

    fn visit_in(&self, node: &mut Value, held: &mut Vec<u16>, in_loop: bool) {
        match node {
            Value::Span(b) => self.visit_in(&mut b.1, held, in_loop),
            Value::Block(b) => self.visit_list(&mut b.operators, held, in_loop),
            Value::Loop(b) => self.visit_list(&mut b.operators, held, true),
            Value::Insert(ops) => self.visit_list(ops, held, in_loop),
            Value::If(c, t, e) => {
                self.visit_in(c, held, in_loop);
                let mark = held.len();
                self.visit_in(t, held, in_loop);
                held.truncate(mark);
                self.visit_in(e, held, in_loop);
                held.truncate(mark);
            }
            // A compiler temp a loop re-mints in place (`OpDatabase` reuses the store the slot
            // names): before the mint — the point every path into the next pass, a `continue`
            // included, goes through — a closure that took the last pass's store keeps it, and
            // the temp is reset so the mint makes a fresh one.  A null written into a compiler
            // temp releases nothing (`bind_lowering`'s `null_reset_of_temp`).
            Value::Call(d, args)
                if in_loop
                    && *d == self.ops.database
                    && let Some(Value::Var(o)) = args.first().map(Value::unspan)
                    && self.data.def(self.d_nr).variables.is_compiler_generated(*o)
                    && let Some((_, caps)) = self.owners.iter().find(|(v, _)| v == o) =>
            {
                let o = *o;
                let mut steps = self.takeovers(o, caps, held);
                if steps.is_empty() {
                    return;
                }
                steps.push(v_if(
                    self.taken(o, caps, held),
                    v_set(o, Value::Call(self.ops.null_ref, Vec::new())),
                    Value::Null,
                ));
                steps.push(std::mem::replace(node, Value::Null));
                *node = v_block(steps, Type::Void, "capture takeover mint");
            }
            Value::Call(d, args) => {
                if *d == self.ops.free_ref
                    && let [arg] = args.as_slice()
                    && let Value::Var(o) = arg.unspan()
                    && let Some((_, caps)) = self.owners.iter().find(|(v, _)| v == o)
                {
                    let o = *o;
                    let mut steps = self.takeovers(o, caps, held);
                    if steps.is_empty() {
                        return;
                    }
                    let free = std::mem::replace(node, Value::Null);
                    steps.push(v_if(self.taken(o, caps, held), Value::Null, free));
                    *node = v_block(steps, Type::Void, "capture takeover");
                    return;
                }
                for a in args {
                    self.visit_in(a, held, in_loop);
                }
            }
            Value::Set(_, v) | Value::Return(v) => self.visit_in(v, held, in_loop),
            _ => {}
        }
    }

    fn visit_list(&self, ops: &mut [Value], held: &mut Vec<u16>, in_loop: bool) {
        let mark = held.len();
        for op in ops.iter_mut() {
            self.visit_in(op, held, in_loop);
            if let Value::Set(h, _) = op.unspan()
                && self.is_fn_var(*h)
                && !held.contains(h)
            {
                held.push(*h);
            }
        }
        held.truncate(mark);
    }

    /// Is the owner slot read by `own` empty?  A record's slots start zeroed (`rec == 0`), not
    /// as the null sentinel, so both count.
    fn empty(&self, own: Value) -> Value {
        v_if(
            Value::Call(self.ops.ref_is_null, vec![own.clone()]),
            Value::Boolean(true),
            v_if(
                Value::Call(self.ops.conv_bool_ref, vec![own]),
                Value::Boolean(false),
                Value::Boolean(true),
            ),
        )
    }

    /// Does a holder's record now own `o`'s store — its owner slot names it?  The release of
    /// `o` is skipped then.  A user's local is never reset here: an assignment to an owning
    /// local releases what it displaces.
    fn taken(&self, o: u16, caps: &[Capture], held: &[u16]) -> Value {
        let ops = self.ops;
        let mut out = Value::Boolean(false);
        for &h in held.iter().rev() {
            for c in caps.iter().rev() {
                let clos = || Value::Call(ops.fn_ref_closure, vec![Value::Var(h)]);
                let own = Value::Call(ops.get_dbref, vec![clos(), Value::Int(i32::from(c.own))]);
                let names = v_if(
                    self.empty(own.clone()),
                    Value::Boolean(false),
                    v_if(
                        Value::Call(ops.distinct, vec![own, Value::Var(o)]),
                        Value::Boolean(false),
                        Value::Boolean(true),
                    ),
                );
                let this = v_if(
                    Value::Call(
                        ops.eq_int,
                        vec![
                            Value::FnRefDnr(h),
                            Value::Int(i32::try_from(c.lambda).unwrap_or(i32::MAX)),
                        ],
                    ),
                    v_if(
                        Value::Call(ops.ref_is_null, vec![clos()]),
                        Value::Boolean(false),
                        v_if(
                            Value::Call(ops.store_live, vec![clos()]),
                            names,
                            Value::Boolean(false),
                        ),
                    ),
                    Value::Boolean(false),
                );
                out = v_if(this, Value::Boolean(true), out);
            }
        }
        out
    }

    /// For each holder in `held` and each capture that may hold `o`: move `o`'s store to the
    /// owner slot where the holder's record names it there.
    fn takeovers(&self, o: u16, caps: &[Capture], held: &[u16]) -> Vec<Value> {
        let ops = self.ops;
        let mut out = Vec::new();
        for &h in held {
            for c in caps {
                let clos = || Value::Call(ops.fn_ref_closure, vec![Value::Var(h)]);
                let slot =
                    |pos: u16| Value::Call(ops.get_dbref, vec![clos(), Value::Int(i32::from(pos))]);
                let take = Value::Call(
                    ops.set_dbref,
                    vec![clos(), Value::Int(i32::from(c.own)), Value::Var(o)],
                );
                let empty_own = v_if(self.empty(slot(c.own)), take, Value::Null);
                let names_o = v_if(
                    Value::Call(ops.distinct, vec![slot(c.slot), Value::Var(o)]),
                    Value::Null,
                    empty_own,
                );
                let live = v_if(
                    Value::Call(ops.store_live, vec![clos()]),
                    names_o,
                    Value::Null,
                );
                let has_record = v_if(
                    Value::Call(ops.ref_is_null, vec![clos()]),
                    Value::Null,
                    live,
                );
                let owner_live = v_if(
                    Value::Call(ops.ref_is_null, vec![Value::Var(o)]),
                    Value::Null,
                    has_record,
                );
                out.push(v_if(
                    Value::Call(
                        ops.eq_int,
                        vec![
                            Value::FnRefDnr(h),
                            Value::Int(i32::try_from(c.lambda).unwrap_or(i32::MAX)),
                        ],
                    ),
                    owner_live,
                    Value::Null,
                ));
            }
        }
        out
    }
}
