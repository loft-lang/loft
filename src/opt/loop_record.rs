// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks
//! `@FR-R-LoopRecord` in the IR phase: a plain no-heap record local declared and minted by a
//! literal inside a loop (`p = Pair { … }` per pass) keeps its store and its record across the
//! passes.  The records are `opt::loop_records`' (the writers' analysis); this writes its answer
//! into the IR, so every backend runs it:
//!
//! - the local's declaration `p = null` moves before the OUTERMOST loop around it (the nest
//!   clause: every pass of every loop reaches the mint) and one `OpFreeRef(p)` follows that
//!   loop; the local's scope becomes the block holding the loop, so its slot lives across the
//!   passes;
//! - in the block that declared it, the per-pass `p = null` and the end-of-body free go;
//! - the mint of a COMPLETE literal (`complete_writes`: every field written by the statements
//!   that follow) is taken only where the local holds no store — `if OpRefIsNull(p) { mint }` —
//!   and a kept pass finds the record the literal then overwrites whole.  A partial literal keeps
//!   its mint, whose reuse arm re-establishes the omitted fields' defaults on the kept store;
//! - the REFILL clause (a record whose vector fields hold no-heap elements, under a complete
//!   literal): the literal's zeros of those fields move into the mint's arm, and a kept pass
//!   clears each vector instead (`OpClearVector`), keeping its block;
//! - a free on an early exit (`return`, `continue`) stays, and is followed by `p = null`, so a
//!   later pass mints afresh (the interpreter's free leaves the variable as it was).
//! - every `return` inside the nest that frees none of it frees the kept record first
//!   (`free_before_returns`): a pass can return before its own mint, still holding the record
//!   an earlier pass kept.  `LOFT_NO_LOOP_RECORD_RETURN_FREE=1` turns that clause off.
//!
//! A function that yields or calls a generator is declined (a live frame may hold the store).
//! `LOFT_NO_LOOP_RECORD=1` turns the rule off on every backend (and `LOFT_NO_LOOP_BUFFER_REUSE=1`
//! with the loop buffers); `LOFT_TRACE_IR_LOOP_RECORD=1` names each record.
use crate::data::{Data, DefType, Type, Value, v_block, v_if};
use crate::database::{Parts, Stores};
use crate::opt::loop_records::{IN_PLACE_SET_OPS, LoopRecord, SCALAR_GETTERS, loop_records};
use std::collections::HashMap;

fn enabled() -> bool {
    !crate::env_once!(std::env::var("LOFT_NO_LOOP_RECORD").is_ok_and(|v| v != "0"))
        && crate::keys::loop_buffer_reuse_enabled()
}

fn trace() -> bool {
    crate::env_once!(std::env::var("LOFT_TRACE_IR_LOOP_RECORD").is_ok_and(|v| v != "0"))
}

struct Ops {
    database: [u32; 2],
    frees: [u32; 3],
    set_int4: u32,
    get_field: u32,
    ref_is_null: u32,
    clear_vector: u32,
    free_ref: u32,
}

/// One admitted record, as the rewrite needs it.
struct Rec {
    lr: LoopRecord,
    complete: bool,
    /// The record's vector fields: `(byte offset, the field's type number)`.
    vectors: Vec<(i32, i32)>,
}

/// Rewrite every admitted loop record of the program; answers how many.
pub fn rewrite_program(data: &mut Data, stores: &Stores) -> usize {
    if !enabled() {
        return 0;
    }
    let ops = Ops {
        database: [data.def_nr("OpDatabase"), data.def_nr("OpDatabaseNP")],
        frees: [
            data.def_nr("OpFreeRef"),
            data.def_nr("OpFreeRefIfDistinct"),
            data.def_nr("OpFreeRefTag"),
        ],
        set_int4: data.def_nr("OpSetInt4"),
        get_field: data.def_nr("OpGetField"),
        ref_is_null: data.def_nr("OpRefIsNull"),
        clear_vector: data.def_nr("OpClearVector"),
        free_ref: data.def_nr("OpFreeRef"),
    };
    let mut laps = crate::opt::laps::PassLaps::new(std::env::var_os("LOFT_TIMING").is_some());
    let apr = crate::opt::apart_records::plan(data, stores);
    laps.lap("apart_plan");
    let mut total = 0usize;
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.def_type != DefType::Function
            || matches!(def_body.code(), Value::Null)
            || def.is_operator()
            || !def.rust().is_empty()
            || calls_a_generator(data, def_body.code())
        {
            laps.lap("skip");
            continue;
        }
        total += literal_clause(data, stores, d, &apr, &ops);
        laps.lap("literal");
        let found = loop_records(data, stores, d);
        laps.lap("loop_records");
        if found.recs.is_empty() {
            continue;
        }
        let recs = admit(data, stores, d, found, &apr, &ops);
        laps.lap("admit");
        if recs.is_empty() {
            continue;
        }
        let _census = crate::rewrite_census::InBody::enter("ir", data.def(d).name());
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let mut hoisted: HashMap<u16, u16> = HashMap::new();
        rewrite(&mut code, &recs, &ops, &mut hoisted, false);
        data.bodies[d as usize].code = code;
        let vars = &mut data.bodies[d as usize].variables;
        for (v, scope) in &hoisted {
            vars.move_scope(*v, *scope);
        }
        let n = hoisted.len();
        laps.lap("rewrite");
        if n == 0 {
            continue;
        }
        data.bodies[d as usize].variables.reset_intervals();
        crate::scopes::compute_function_intervals(data, d);
        crate::scopes::assign_function_slots(data, d);
        laps.lap("intervals");
        let refill = hoisted.keys().filter(|v| recs[v].lr.refill).count();
        if trace() {
            let vars = data.body(d).variables();
            for v in hoisted.keys() {
                eprintln!(
                    "[ir-loop-record] fn={} {} kept across the passes{}",
                    data.def(d).name(),
                    vars.name(*v),
                    if recs[v].lr.refill { " (refill)" } else { "" }
                );
            }
        }
        crate::rewrite_census::fired("R-LoopRecord", n - refill);
        crate::rewrite_census::fired("R-LoopRecord/refill", refill);
        total += n;
    }
    laps.report("loop_record", data.definitions());
    total
}

/// The admitted records of function `d` the rewrite takes: a reference local no other rule
/// owns, and — for the refill clause — a complete literal with vector fields to keep.
fn admit(
    data: &Data,
    stores: &Stores,
    d: u32,
    found: crate::opt::loop_records::LoopRecords,
    apr: &crate::opt::apart_records::RecPlan,
    ops: &Ops,
) -> HashMap<u16, Rec> {
    let complete = crate::complete_writes::complete_writes(data, stores, d).db_vars;
    // A record another rule owns (`opt::buffer_owner`: an apart record holds no store at
    // all, which a kept store cannot beat) is left to it.
    let owned = crate::opt::buffer_owner::owners(data, stores, d, apr);
    let def = data.def(d);
    let def_body = data.body(d);
    let vars = def_body.variables();
    let mut recs: HashMap<u16, Rec> = HashMap::new();
    for (v, rec) in found.recs {
        let Type::Reference(_, _) = vars.tp(v).base() else {
            continue;
        };
        if let Some(owner) = owned.get(&v) {
            if trace() {
                eprintln!(
                    "[ir-loop-record] fn={} {} left: {}",
                    def.name(),
                    vars.name(v),
                    owner.why()
                );
            }
            continue;
        }
        let vectors = if rec.refill {
            record_type(def_body.code(), v, ops)
                .map(|tp| vector_fields(stores, tp))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        // The refill clause keeps its vectors only under a complete literal: a partial
        // one's prefill would zero a kept vector's slot and strand its block.
        let complete = complete.contains(&v);
        if rec.refill && (!complete || vectors.is_empty()) {
            continue;
        }
        recs.insert(
            v,
            Rec {
                lr: rec,
                complete,
                vectors,
            },
        );
    }
    recs
}

/// Does `code` call a function that answers a generator, or yield itself?
fn calls_a_generator(data: &Data, code: &Value) -> bool {
    code.any_node(&mut |n| match n {
        Value::Yield(_) => true,
        Value::Call(d, _) => {
            (*d as usize) < data.definitions.len()
                && matches!(data.def(*d).returned().base(), Type::Iterator(..))
        }
        _ => false,
    })
}

fn var_of(v: Option<&Value>) -> Option<u16> {
    match v.map(Value::unspan) {
        Some(Value::Var(x)) => Some(*x),
        _ => None,
    }
}

fn int_of(v: Option<&Value>) -> Option<i32> {
    match v.map(Value::unspan) {
        Some(Value::Int(n)) => Some(*n),
        _ => None,
    }
}

/// The type number `v`'s mint names (`OpDatabase*(v, tp)`).
fn record_type(code: &Value, v: u16, ops: &Ops) -> Option<u16> {
    let mut tp = None;
    code.walk(&mut |n| {
        if let Value::Call(op, a) = n
            && ops.database.contains(op)
            && var_of(a.first()) == Some(v)
        {
            tp = int_of(a.get(1)).and_then(|t| u16::try_from(t).ok());
        }
    });
    tp
}

/// The vector fields of record type `tp`: `(byte offset, the field's type number)`.
fn vector_fields(stores: &Stores, tp: u16) -> Vec<(i32, i32)> {
    let Some(Parts::Struct(fields)) = stores.types.get(tp as usize).map(|t| &t.parts) else {
        return Vec::new();
    };
    fields
        .iter()
        .filter(|f| {
            matches!(
                stores.types.get(f.content as usize).map(|c| &c.parts),
                Some(Parts::Vector(_))
            )
        })
        .map(|f| (i32::from(f.position), i32::from(f.content)))
        .collect()
}

/// Rewrite the statement lists under `v`.  `hoisted` collects each record whose declaration
/// moved, with the scope it moved to.
fn rewrite(
    v: &mut Value,
    recs: &HashMap<u16, Rec>,
    ops: &Ops,
    hoisted: &mut HashMap<u16, u16>,
    in_loop: bool,
) {
    // The outermost loops of this block that keep a record, by their place in its list.
    let mut kept: Vec<(usize, Vec<u16>)> = Vec::new();
    if let Value::Block(bl) | Value::Loop(bl) = v.unspan_mut() {
        let scope = bl.scope;
        let old = std::mem::take(&mut bl.operators);
        let mut out: Vec<Value> = Vec::with_capacity(old.len());
        for stmt in old {
            // The outermost loop of a record: its declaration before, its free after.
            let loop_scope = match stmt.unspan() {
                Value::Loop(lp) => Some(lp.scope),
                _ => None,
            };
            let mine: Vec<u16> = loop_scope
                .map(|ls| {
                    let mut m: Vec<u16> = recs
                        .iter()
                        .filter(|(_, r)| r.lr.loop_scope == ls)
                        .map(|(v, _)| *v)
                        .collect();
                    m.sort_unstable();
                    m
                })
                .unwrap_or_default();
            for r in &mine {
                out.push(Value::Set(*r, Box::new(Value::Null)));
                hoisted.insert(*r, scope);
            }
            statement(stmt, scope, recs, ops, &mut out);
            if !mine.is_empty() {
                kept.push((out.len() - 1, mine.clone()));
            }
            for r in &mine {
                out.push(Value::Call(ops.free_ref, vec![Value::Var(*r)]));
            }
        }
        bl.operators = out;
    }
    let inner = in_loop || matches!(v.unspan(), Value::Loop(_));
    v.for_each_child_mut(&mut |c| rewrite(c, recs, ops, hoisted, inner));
    if let Value::Block(bl) | Value::Loop(bl) = v.unspan_mut()
        && crate::keys::loop_record_return_free_enabled()
    {
        for (at, mine) in kept {
            free_before_returns(&mut bl.operators[at], &mine, ops);
        }
    }
}

/// Every `return` inside a loop that keeps records `mine` frees them first, unless its own
/// block already frees one ahead of it.  The record outlives the pass that minted it, so a
/// `return` the source wrote where the local was not yet declared — at the head of a later
/// pass, in an outer loop of the nest — holds the record kept from an earlier pass, and the
/// one free after the loop never runs on that path (loft#2681).  On the first pass the local
/// is null and the free does nothing.  `break` and `continue` need none: the first reaches
/// the free after the loop, the second the next pass, which keeps the record.  Enforces
/// @FR-H-FreeAll for @FR-R-LoopRecord.
fn free_before_returns(v: &mut Value, mine: &[u16], ops: &Ops) {
    let free_of = |r: u16| Value::Call(ops.free_ref, vec![Value::Var(r)]);
    if let Value::Block(bl) | Value::Loop(bl) = v.unspan_mut() {
        let old = std::mem::take(&mut bl.operators);
        let mut out: Vec<Value> = Vec::with_capacity(old.len() + mine.len());
        for mut stmt in old {
            if let Value::Return(inner) = stmt.unspan_mut() {
                free_before_returns(inner, mine, ops);
                for r in mine {
                    let freed = out.iter().any(|o| match o.unspan() {
                        Value::Call(op, a) => {
                            ops.frees.contains(op) && var_of(a.first()) == Some(*r)
                        }
                        _ => false,
                    });
                    if !freed {
                        out.push(free_of(*r));
                    }
                }
            } else {
                free_before_returns(&mut stmt, mine, ops);
            }
            out.push(stmt);
        }
        bl.operators = out;
        return;
    }
    if let Value::Return(inner) = v.unspan_mut() {
        // A `return` that is no statement of a block: a block of the frees and the return.
        free_before_returns(inner, mine, ops);
        let ret = std::mem::replace(v, Value::Null);
        let mut ops_list: Vec<Value> = mine.iter().map(|r| free_of(*r)).collect();
        ops_list.push(ret);
        *v = v_block(ops_list, Type::Never, "loop record return");
        return;
    }
    v.for_each_child_mut(&mut |c| free_before_returns(c, mine, ops));
}

/// Emit statement `stmt` of a block of `scope` (or what replaces it) into `out`.
fn statement(stmt: Value, scope: u16, recs: &HashMap<u16, Rec>, ops: &Ops, out: &mut Vec<Value>) {
    match stmt.unspan() {
        // The per-pass declaration, in the block that declared the record.
        Value::Set(v, rhs)
            if matches!(rhs.unspan(), Value::Null)
                && recs.get(v).is_some_and(|r| r.lr.decl_block == scope) => {}
        // A free of the record: its end-of-body free goes; any other (an early exit's) stays
        // and nulls the local, so a later pass mints afresh.
        Value::Call(op, a)
            if ops.frees.contains(op)
                && var_of(a.first()).is_some_and(|v| recs.contains_key(&v)) =>
        {
            let v = var_of(a.first()).unwrap_or(u16::MAX);
            if recs[&v].lr.decl_block != scope {
                out.push(stmt.clone());
                out.push(Value::Set(v, Box::new(Value::Null)));
            }
        }
        // The mint of a complete literal: taken only where the local holds no store; the
        // refill clause's vector zeros go into that arm, a kept pass clearing each vector.
        Value::Call(op, a)
            if ops.database.contains(op)
                && var_of(a.first()).is_some_and(|v| {
                    recs.get(&v)
                        .is_some_and(|r| r.complete && r.lr.decl_block == scope)
                }) =>
        {
            let v = var_of(a.first()).unwrap_or(u16::MAX);
            let r = &recs[&v];
            let mut mint = vec![stmt.clone()];
            let mut keep: Vec<Value> = Vec::new();
            for (off, ftp) in &r.vectors {
                mint.push(Value::Call(
                    ops.set_int4,
                    vec![Value::Var(v), Value::Int(*off), Value::Int(0)],
                ));
                keep.push(Value::Call(
                    ops.clear_vector,
                    vec![Value::Call(
                        ops.get_field,
                        vec![Value::Var(v), Value::Int(*off), Value::Int(*ftp)],
                    )],
                ));
            }
            let other = if keep.is_empty() {
                Value::Null
            } else {
                v_block(keep, Type::Void, "loop record keep")
            };
            out.push(v_if(
                Value::Call(ops.ref_is_null, vec![Value::Var(v)]),
                v_block(mint, Type::Void, "loop record mint"),
                other,
            ));
        }
        // The literal's zero of a refill record's vector field: now in the mint's arm.
        Value::Call(op, a)
            if *op == ops.set_int4
                && int_of(a.get(2)) == Some(0)
                && var_of(a.first()).is_some_and(|v| {
                    recs.get(&v).is_some_and(|r| {
                        r.complete
                            && r.lr.decl_block == scope
                            && int_of(a.get(1))
                                .is_some_and(|off| r.vectors.iter().any(|(o, _)| *o == off))
                    })
                }) => {}
        _ => out.push(stmt),
    }
}

/// THE LITERAL CLAUSE (`@FR-R-LoopRecord`): a record literal's temporary — the local a literal in
/// value position is built in, declared null outside every loop and freed after them — minted
/// inside a loop keeps its store across the passes: its mint is taken only where it holds no
/// store.  A later pass's mint would make the same store again in place, so the record is the
/// same one at the same place either way; the complete literal then writes every field over it.
/// Admitted for a no-heap record whose every literal is complete, where every mention is its
/// declaration, its literal (the mint, the field writes, the literal's value), a free outside
/// every loop or the kept side of an `OpFreeRefIfDistinct`, and where the literal's value goes
/// only where no handle to it outlives the pass: a loft callee's parameter its return does not
/// borrow (`@FR-O-Borrow`), or a local `c` that is copied out (`OpCopyRecord`), freed as the
/// distinct side of `OpFreeRefIfDistinct(c, t)`, or viewed whole (`p = OpGetField(c, 0, tp)`)
/// by a view only scalar fields are read through.  Answers how many temporaries it kept.
fn literal_clause(
    data: &mut Data,
    stores: &Stores,
    d: u32,
    apr: &crate::opt::apart_records::RecPlan,
    ops: &Ops,
) -> usize {
    let kept = literal_temporaries(data, stores, d, apr, ops);
    if kept.is_empty() {
        return 0;
    }
    let _census = crate::rewrite_census::InBody::enter("ir", data.def(d).name());
    let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
    guard_literal_mints(&mut code, &kept, ops);
    data.bodies[d as usize].code = code;
    if trace() {
        let vars = data.body(d).variables();
        let mut names: Vec<&str> = kept.iter().map(|v| vars.name(*v)).collect();
        names.sort_unstable();
        for n in names {
            eprintln!(
                "[ir-loop-record] fn={} {n} kept across the passes (literal)",
                data.def(d).name()
            );
        }
    }
    crate::rewrite_census::fired("R-LoopRecord/literal", kept.len());
    kept.len()
}

/// The temporary a record literal `n` is built in: a block whose first statement mints `t`
/// and whose value is `t`, seen through one-statement blocks.
fn literal_of(n: &Value, ops: &Ops) -> Option<u16> {
    match n.unspan() {
        Value::Block(b) if b.operators.len() == 1 => literal_of(&b.operators[0], ops),
        Value::Block(b) if b.operators.len() >= 2 => {
            let t = var_of(b.operators.last())?;
            matches!(b.operators[0].unspan(), Value::Call(op, a)
                if ops.database.contains(op) && var_of(a.first()) == Some(t))
            .then_some(t)
        }
        _ => None,
    }
}

/// What the literal clause tracks in one function.
struct Lit<'a> {
    data: &'a Data,
    ops: &'a Ops,
    /// The temporaries, each with whether a mint of it stands inside a loop.
    temps: HashMap<u16, bool>,
    /// Locals bound to a temporary's literal, and the views of those, each to its temporary.
    alias: HashMap<u16, u16>,
    view: HashMap<u16, u16>,
    declined: std::collections::HashSet<u16>,
}

impl<'a> Lit<'a> {
    fn root(&self, x: u16) -> Option<u16> {
        if self.temps.contains_key(&x) {
            return Some(x);
        }
        self.alias.get(&x).or_else(|| self.view.get(&x)).copied()
    }

    fn name_of(&self, op: u32) -> &'a str {
        if (op as usize) < self.data.definitions.len() {
            self.data.def(op).name()
        } else {
            ""
        }
    }

    /// The literal of `temp` at `node`: the mint and the field writes; the written values walk
    /// on.
    fn literal(&mut self, node: &Value, temp: u16, in_loop: bool) {
        match node.unspan() {
            Value::Block(block) if block.operators.len() == 1 => {
                self.literal(&block.operators[0], temp, in_loop);
            }
            Value::Block(block) => {
                if in_loop {
                    self.temps.insert(temp, true);
                }
                let last = block.operators.len() - 1;
                for (at, stmt) in block.operators.iter().enumerate() {
                    match stmt.unspan() {
                        _ if at == 0 || at == last => {}
                        Value::Call(op, args)
                            if var_of(args.first()) == Some(temp)
                                && matches!(
                                    args.get(1).map(Value::unspan),
                                    Some(Value::Int(_))
                                )
                                && IN_PLACE_SET_OPS.contains(&self.name_of(*op)) =>
                        {
                            for value in args.iter().skip(2) {
                                self.check(value, in_loop);
                            }
                        }
                        other => self.check(other, in_loop),
                    }
                }
            }
            _ => {}
        }
    }

    /// Every mention under `node`, judged by its parent.
    fn check(&mut self, node: &Value, in_loop: bool) {
        let ops = self.ops;
        match node.unspan() {
            Value::Var(var) => {
                if let Some(temp) = self.root(*var) {
                    self.declined.insert(temp);
                }
            }
            Value::Loop(_) => node.for_each_child(&mut |child| self.check(child, true)),
            Value::Block(_) if literal_of(node, ops).is_some() => {
                // A literal no accepted parent consumed.
                let temp = literal_of(node, ops).unwrap_or(u16::MAX);
                if self.temps.contains_key(&temp) {
                    self.declined.insert(temp);
                    self.literal(node, temp, in_loop);
                } else {
                    node.for_each_child(&mut |child| self.check(child, in_loop));
                }
            }
            // A free of a temporary in a block that then returns: no later pass follows it.
            Value::Block(block)
                if matches!(
                    block.operators.last().map(Value::unspan),
                    Some(Value::Return(_))
                ) =>
            {
                for stmt in &block.operators {
                    match stmt.unspan() {
                        Value::Call(op, args)
                            if ops.frees.contains(op)
                                && *op != ops.frees[1]
                                && var_of(args.first())
                                    .is_some_and(|temp| self.temps.contains_key(&temp))
                                && args.len() == 1 => {}
                        _ => self.check(stmt, in_loop),
                    }
                }
            }
            Value::Set(var, rhs) if self.root(*var).is_some() => self.bind(*var, rhs, in_loop),
            Value::Call(op, args) => self.call(*op, args, in_loop),
            _ => node.for_each_child(&mut |child| self.check(child, in_loop)),
        }
    }

    /// A binding of `var`, a temporary, a local bound to its literal or a view of that local.
    fn bind(&mut self, var: u16, rhs: &Value, in_loop: bool) {
        let ops = self.ops;
        let temp = self.root(var).unwrap_or(u16::MAX);
        let is_alias = self.alias.contains_key(&var);
        let ok = if var == temp {
            matches!(rhs.unspan(), Value::Null) && !in_loop
        } else if is_alias {
            literal_of(rhs, ops) == Some(temp)
        } else {
            matches!(rhs.unspan(), Value::Call(op, args) if *op == ops.get_field
                && var_of(args.first()).is_some_and(|bound| self.alias.get(&bound) == Some(&temp))
                && int_of(args.get(1)) == Some(0))
        };
        if !ok {
            self.declined.insert(temp);
        }
        if var != temp && is_alias && ok {
            self.literal(rhs, temp, in_loop);
        } else if !ok {
            self.check(rhs, in_loop);
        }
    }

    fn call(&mut self, op: u32, a: &[Value], in_loop: bool) {
        let ops = self.ops;
        let first = var_of(a.first()).and_then(|x| self.root(x).map(|r| (x, r)));
        let name = self.name_of(op);
        if let Some((x, r)) = first {
            let ok = if ops.frees.contains(&op) && op != ops.frees[1] {
                // A plain free of the temporary, outside every loop.
                x == r && !in_loop
            } else if op == ops.frees[1] {
                // `OpFreeRefIfDistinct(c, t)` frees `c` only where it is not `t`'s store.
                self.alias.get(&x) == Some(&r) && var_of(a.get(1)) == Some(r)
            } else if name == "OpCopyRecord" {
                self.alias.get(&x) == Some(&r)
            } else {
                SCALAR_GETTERS.contains(&name)
                    && self.view.get(&x) == Some(&r)
                    && int_of(a.get(1)).is_some()
            };
            if !ok {
                self.declined.insert(r);
            }
            for c in a.iter().skip(1) {
                if !(op == ops.frees[1] && var_of(Some(c)) == Some(r)) {
                    self.check(c, in_loop);
                }
            }
            return;
        }
        let native = (op as usize) >= self.data.definitions.len()
            || self.data.is_native_callee(op)
            || !self.data.def(op).rust().is_empty();
        let deps = if native {
            Vec::new()
        } else {
            self.data.def(op).returned().depend()
        };
        for (i, c) in a.iter().enumerate() {
            match literal_of(c, ops).filter(|t| self.temps.contains_key(t)) {
                Some(t) => {
                    if native || u16::try_from(i).is_ok_and(|p| deps.contains(&p)) {
                        self.declined.insert(t);
                    }
                    self.literal(c, t, in_loop);
                }
                None => self.check(c, in_loop),
            }
        }
    }
}

/// The temporaries of function `d` the literal clause keeps.
fn literal_temporaries(
    data: &Data,
    stores: &Stores,
    d: u32,
    apr: &crate::opt::apart_records::RecPlan,
    ops: &Ops,
) -> std::collections::HashSet<u16> {
    let def = data.def(d);
    let def_body = data.body(d);
    let vars = def_body.variables();
    let code = def_body.code();
    // The candidates: every local a literal is built in, of a plain no-heap record type.
    let mut temps: HashMap<u16, bool> = HashMap::new();
    code.walk(&mut |n| {
        if let Some(t) = literal_of(n, ops)
            && !matches!(vars.tp(t), Type::Optional(_))
            && !vars.is_captured(t)
            && let Type::Reference(r, _) = vars.tp(t).peel_link()
            && data.def_type(*r) == DefType::Struct
            && crate::opt::loop_records::all_scalar_record(data, *r)
        {
            temps.insert(t, false);
        }
    });
    if temps.is_empty() {
        return std::collections::HashSet::default();
    }
    // The locals bound to a literal, and the whole views of those.
    let mut alias: HashMap<u16, u16> = HashMap::new();
    code.walk(&mut |n| {
        if let Value::Set(c, rhs) = n
            && let Some(t) = literal_of(rhs, ops).filter(|t| temps.contains_key(t))
            && *c != t
        {
            alias.insert(*c, t);
        }
    });
    let mut view: HashMap<u16, u16> = HashMap::new();
    code.walk(&mut |n| {
        if let Value::Set(p, rhs) = n
            && let Value::Call(g, a) = rhs.unspan()
            && *g == ops.get_field
            && let Some(t) = var_of(a.first()).and_then(|c| alias.get(&c))
        {
            view.insert(*p, *t);
        }
    });
    let mut lit = Lit {
        data,
        ops,
        temps,
        alias,
        view,
        declined: std::collections::HashSet::default(),
    };
    lit.check(code, false);
    let complete = crate::complete_writes::complete_writes(data, stores, d).db_vars;
    let owned = crate::opt::buffer_owner::owners(data, stores, d, apr);
    lit.temps
        .iter()
        .filter(|(t, in_loop)| {
            **in_loop && !lit.declined.contains(t) && complete.contains(t) && !owned.contains_key(t)
        })
        .map(|(t, _)| *t)
        .collect()
}

/// Each literal of a kept temporary takes its mint only where the temporary holds no store.
fn guard_literal_mints(v: &mut Value, kept: &std::collections::HashSet<u16>, ops: &Ops) {
    if let Some(t) = literal_of(v, ops).filter(|t| kept.contains(t)) {
        let mut at: &mut Value = v;
        while let Value::Block(b) = at.unspan_mut() {
            if b.operators.len() == 1 {
                at = &mut b.operators[0];
                continue;
            }
            let mint = std::mem::replace(&mut b.operators[0], Value::Null);
            b.operators[0] = v_if(
                Value::Call(ops.ref_is_null, vec![Value::Var(t)]),
                v_block(vec![mint], Type::Void, "loop record mint"),
                Value::Null,
            );
            for op in b.operators.iter_mut().skip(1) {
                guard_literal_mints(op, kept, ops);
            }
            return;
        }
        return;
    }
    v.for_each_child_mut(&mut |c| guard_literal_mints(c, kept, ops));
}
