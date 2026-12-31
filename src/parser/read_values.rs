// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent): a fresh value only read dies with its expression

//! `@FR-H-Drop`'s read clause: a FRESH value that the program only reads and never holds — a
//! call's result passed on as an argument (`len(mk())`), projected (`mk()[1].n`), walked
//! (`for h in mk()`) or tested (`if len(mk()) > 1`) — dies when the expression that made it is
//! finished.  The rewrite gives each such value a holder of its own, the hidden local a reader
//! would write by hand: `x = len(mk());` becomes `x = { _read_N = mk(); len(_read_N) };`, so the
//! holder's own release runs at the end of the expression, through every hook the value owns.
//!
//! Only a value whose type owns a droppable is given one: a store's free has no observable
//! moment.  A value handed on is left alone — bound (`r = mk()`), stored (`b.f = mk()`, a
//! literal's field), appended (`w += mk()`) or returned — because its new holder releases it
//! once (`@FR-H-Move`).  So is a bind whose value can still borrow from the fresh one
//! (`e = mk()[1]`): that name holds part of it, and the whole lives as long as the name.
//! `LOFT_NO_READ_SCOPE=1` leaves every read value as it was: released by no one when it is a
//! collection, at the end of its block when it is a record.

use super::Parser;
use crate::data::{DefType, Deps, Type, Value, v_block, v_set};

/// The hoists one full expression collects: each `Set(holder, value)` in evaluation order.
struct Reads {
    hoists: Vec<Value>,
    /// A call that is not an operator ran earlier in this expression.  A fresh value found after
    /// one is left in place: hoisting it would run it before that call.
    called: bool,
    /// The expression reads an inline `??` whose temp holds a record that owns a droppable (a
    /// call's answer, a generator's yield): the temp holds the record, and the `read` block around the expression is where it dies (the scope pass
    /// homes the `??`'s temps there, `Scopes::ncc_statement_scope`).
    coalesce: bool,
}

/// Blocks whose operators are statements of their own: each is a full expression.  Any other
/// block in an expression (a format string's, a literal's, a projection's holder) is part of
/// the expression it sits in.
/// A value of this type holds no store, so nothing that yields it can keep a borrow.
fn is_scalar_like(tp: &Type) -> bool {
    matches!(tp.base(), Type::Void | Type::Never | Type::Text(_)) || crate::data::is_scalar(tp)
}

fn is_statement_list(name: &str) -> bool {
    matches!(name, "block" | "For block" | "break" | "read" | "discard")
}

impl Parser {
    /// Give every fresh value a read position holds a hidden local of its own, released when
    /// its expression ends (see the module header).  Runs once the body is final (pass 2).
    pub(super) fn release_read_values(&mut self, body: &mut Value) {
        if self.default || crate::env_once!(std::env::var_os("LOFT_NO_READ_SCOPE").is_some()) {
            return;
        }
        self.rv_node(body, &Type::Void);
    }

    /// A statement list: each operator is a full expression; the last carries the block's type.
    /// A last operator that yields the block's value is left whole: the value flows out to
    /// whoever holds the block, and a holder declared around it would end with its release,
    /// after the value (a function's tail lowering reads that release as the answer, so
    /// `fn f() -> integer { mk(9).k }` answered 0).  What it reads is released where the value
    /// lands, as before; a vector it reads is named in place by `scopes::unnamed_vectors`.  A
    /// statement or a `Void` tail is wrapped as any statement is.
    fn rv_list(&mut self, ops: &mut [Value], result: &Type) {
        let n = ops.len();
        let yields = !matches!(result.base(), Type::Void | Type::Never);
        for (i, op) in ops.iter_mut().enumerate() {
            if i + 1 == n && yields {
                self.rv_value_tail(op);
                continue;
            }
            self.rv_node(op, &Type::Void);
        }
    }

    /// The value a block yields: a nested statement list or an `if` is walked for the
    /// statements inside it, the value itself is not wrapped.
    fn rv_value_tail(&mut self, op: &mut Value) {
        match op.unspan_mut() {
            Value::Block(bl) if is_statement_list(bl.name) && bl.name != "For block" => {
                let result = bl.result.clone();
                self.rv_list(&mut bl.operators, &result);
            }
            Value::If(cond, then, other) => {
                self.rv_wrap(cond, &Type::Boolean, false);
                self.rv_arm(then);
                self.rv_arm(other);
            }
            _ => {}
        }
    }

    /// One full expression `op` of type `tp`.
    fn rv_node(&mut self, op: &mut Value, tp: &Type) {
        match op.unspan_mut() {
            Value::Block(bl) if bl.name == "For block" => {
                self.rv_for_iterable(op);
            }
            Value::Block(bl) if is_statement_list(bl.name) => {
                let result = bl.result.clone();
                self.rv_list(&mut bl.operators, &result);
            }
            Value::Loop(bl) => {
                let result = bl.result.clone();
                self.rv_list(&mut bl.operators, &result);
            }
            // A test is its own full expression: its values die before an arm runs, and a
            // loop's test once per evaluation.  The arms are statement lists of their own.
            Value::If(cond, then, other) => {
                self.rv_wrap(cond, &Type::Boolean, false);
                self.rv_arm(then);
                self.rv_arm(other);
            }
            // Each arm of a `parallel` block is a statement of its own.
            Value::Parallel(arms) => {
                for arm in arms {
                    self.rv_node(arm, &Type::Void);
                }
            }
            // The bound value itself is handed on; what it reads is not.
            Value::Set(x, value) => {
                let x_tp = self.vars.tp(*x).clone();
                let held = !is_scalar_like(&x_tp);
                self.rv_wrap(value, &x_tp, held);
            }
            // A block's last value flows out to whoever holds the block's value.
            _ => self.rv_wrap(op, tp, !is_scalar_like(tp)),
        }
    }

    /// An `if` arm: a block is a statement list; a bare value is left as it is, because it runs
    /// only on its own path and no holder can be declared around it here.
    fn rv_arm(&mut self, arm: &mut Value) {
        if let Value::Block(bl) = arm.unspan_mut()
            && is_statement_list(bl.name)
        {
            let result = bl.result.clone();
            self.rv_list(&mut bl.operators, &result);
        }
    }

    /// Hoist the fresh values `e` reads into holders declared in a block around `e`.
    /// `held`: what `e` yields is kept by its destination (a bind, a block's value), so a
    /// fresh value it projects from is held with it, not read.
    fn rv_wrap(&mut self, e: &mut Value, tp: &Type, held: bool) {
        let mut reads = Reads {
            hoists: Vec::new(),
            called: false,
            coalesce: false,
        };
        self.rv_expr(e, &mut reads, held);
        if reads.hoists.is_empty() && !reads.coalesce {
            return;
        }
        let inner = std::mem::replace(e, Value::Null);
        reads.hoists.push(inner);
        *e = v_block(reads.hoists, tp.clone(), "read");
    }

    /// Walk `e` in evaluation order, hoisting each fresh value an operand position reads.
    /// `held` says that what `e` yields is kept beyond the expression (a bind of a record, a
    /// tuple's member, a value handed to an operator that may take it over): a projection
    /// passes that on to its base, so `t = (mk().h, 1)` keeps `mk()` alive with `t` while
    /// `t = (len(mk()), 1)` releases it — a reader yields a value of its own.
    fn rv_expr(&mut self, e: &mut Value, reads: &mut Reads, held: bool) {
        match e.unspan_mut() {
            Value::Call(d, args) => {
                let d = *d;
                let projection = crate::use_analysis::is_projection_op(&self.data, d);
                let reader = self.rv_reads_operands(d);
                let holds = !projection && reader && self.rv_answer_holds_operands(d);
                for (i, a) in args.iter_mut().enumerate() {
                    let a_held = if projection || holds {
                        held && (holds || i == 0)
                    } else {
                        !reader
                    };
                    if !a_held && reader && !reads.called && self.rv_hoist(a, reads) {
                        continue;
                    }
                    self.rv_expr(a, reads, a_held);
                }
                if !self.data.def(d).name().starts_with("Op") {
                    reads.called = true;
                }
            }
            Value::CallRef(f, args) => {
                // A function value answering a function may answer a closure over an operand,
                // which lives as long as that answer is held.
                let answers_fn = matches!(
                    self.vars.tp(*f).base(),
                    Type::Function(_, r, _, _) if matches!(r.base(), Type::Function(..))
                );
                for a in args.iter_mut() {
                    if !reads.called && (!answers_fn || !held) && self.rv_hoist(a, reads) {
                        continue;
                    }
                    self.rv_expr(a, reads, false);
                }
                reads.called = true;
            }
            Value::Block(bl) if is_statement_list(bl.name) => {
                let result = bl.result.clone();
                self.rv_list(&mut bl.operators, &result);
                reads.called = true;
            }
            Value::Block(bl) => {
                // A `??` whose subject is a fresh record and whose value nothing holds: the
                // record dies with the expression, as a hoisted value does.
                if bl.name == "ncc"
                    && !held
                    && let Some(Value::Set(t, _)) = bl.operators.first().map(Value::unspan)
                    && self.data.type_owns_droppable_anywhere(self.vars.tp(*t))
                {
                    reads.coalesce = true;
                }
                let n = bl.operators.len();
                for (i, op) in bl.operators.iter_mut().enumerate() {
                    self.rv_expr(op, reads, held && i + 1 == n);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    self.rv_expr(op, reads, held);
                }
            }
            Value::Tuple(ops) => {
                for op in ops {
                    self.rv_expr(op, reads, true);
                }
            }
            Value::Set(_, v) | Value::Return(v) | Value::Yield(v) => {
                self.rv_expr(v, reads, true);
            }
            Value::Drop(v) => self.rv_expr(v, reads, false),
            // Only the test runs every time; the arms run on their own paths.
            Value::If(cond, then, other) => {
                self.rv_expr(cond, reads, false);
                self.rv_arm(then);
                self.rv_arm(other);
                reads.called = true;
            }
            Value::Loop(bl) => {
                let result = bl.result.clone();
                self.rv_list(&mut bl.operators, &result);
                reads.called = true;
            }
            _ => {}
        }
    }

    /// Does `d` only READ the operands it is handed, so a fresh one it is given dies when the
    /// expression ends?  A loft function does: a parameter is a view, never an owner, so the
    /// callee keeps nothing it was not copied.  So does a projection, a length or value reader
    /// and a format operator.  Every other operator may take its operand over — a copy that
    /// frees its source (`OpSets::freed_source_arg`, `p.h = mk()`), an append that moves the
    /// elements — and a native may keep what it is handed, so their operands keep the holder
    /// they have; giving one a second holder would release it twice.
    fn rv_reads_operands(&self, d: u32) -> bool {
        let name = self.data.def(d).name();
        if name.starts_with("Op") {
            return crate::use_analysis::is_projection_op(&self.data, d)
                || crate::op_sets::is_length_op_name(name)
                || crate::op_sets::is_value_reader_name(name)
                || name.starts_with("OpFormat");
        }
        self.data.loft_defined(d) || crate::op_sets::is_length_op_name(name)
    }

    /// Can the answer of `d` hold one of its operands?  A place return (`-> &T`) points into
    /// one, a closure may capture one and take its store over (`(L-CapOwn)`), and an answer
    /// typed as depending on a parameter the caller passes views it.  Such a call's operands
    /// live as long as its answer: held where the answer is held.
    /// `LOFT_NO_READ_KEEPER=1` reads every operand of a loft function as only read again.
    fn rv_answer_holds_operands(&self, d: u32) -> bool {
        if crate::env_once!(std::env::var_os("LOFT_NO_READ_KEEPER").is_some()) {
            return false;
        }
        let def = self.data.def(d);
        def.returned_ref
            || matches!(def.returned.base(), Type::Function(..))
            || def.returned.depend().iter().any(|p| {
                def.attributes()
                    .get(usize::from(*p))
                    .is_some_and(|a| !a.hidden)
            })
    }

    /// When `a` is a fresh value a read position holds — a call answering a type that owns a
    /// droppable, or a projection's holder around one — bind it to a new hidden local, record
    /// the bind and read the local in its place.
    fn rv_hoist(&mut self, a: &mut Value, reads: &mut Reads) -> bool {
        // A member read through a record a call answers (`ms().h.n`) holds the record in a work
        // ref that lives to the function's end: the projection reads the hidden local instead,
        // as `t = ms(); t.h.n` does.
        if let Value::Block(bl) = a.unspan_mut()
            && bl.name == "inline ref view"
            && let [Value::Set(h, value), Value::Call(pd, pargs)] = bl.operators.as_mut_slice()
            && matches!(pargs.first().map(Value::unspan), Some(Value::Var(r)) if r == h)
            && let Some(tp) = self.rv_fresh_type(value)
        {
            self.rv_expr(value, reads, false);
            let held = self.create_unique("read", &tp);
            self.vars.mark_user_named(held);
            let call = std::mem::replace(value.as_mut(), Value::Null);
            reads.hoists.push(v_set(held, call));
            pargs[0] = Value::Var(held);
            *a = Value::Call(*pd, std::mem::take(pargs));
            return true;
        }
        let call = match a.unspan_mut() {
            Value::Block(bl)
                if bl.name == "inline_container"
                    && bl.operators.len() == 2
                    && matches!(
                        (bl.operators[0].unspan(), bl.operators[1].unspan()),
                        (Value::Set(h, _), Value::Var(r)) if h == r
                    ) =>
            {
                let Value::Set(_, v) = bl.operators[0].unspan_mut() else {
                    return false;
                };
                v.as_mut()
            }
            other => other,
        };
        let Some(tp) = self.rv_fresh_type(call) else {
            return false;
        };
        // Its own operands run before it, so their reads are hoisted first.  A branch runs its
        // arms where it is hoisted to, ahead of what follows.
        let called = reads.called;
        self.rv_expr(call, reads, false);
        reads.called = called;
        let held = self.create_unique("read", &tp);
        self.vars.mark_user_named(held);
        let value = std::mem::replace(call, Value::Null);
        reads.hoists.push(v_set(held, value));
        *a = Value::Var(held);
        true
    }

    /// The holder type of a fresh value: a call to a function (not an operator, not a
    /// projection) answering a type that owns a droppable, delivered into a return buffer.
    fn rv_fresh_type(&self, v: &Value) -> Option<Type> {
        // A struct literal (`O { … }.h` handed on): its record is built in a work ref of the
        // frame's, which a local bind of the literal adopts.
        if let Value::Block(bl) = v.unspan()
            && bl.name == "Object"
            && self.data.type_owns_droppable_anywhere(&bl.result)
        {
            return Some(bl.result.without_deps());
        }
        if crate::keys::binds_in_arms()
            && let Some(tp) = self.rv_fresh_branch(v)
        {
            return Some(tp);
        }
        // A call through a function value answers a store of its own (loft#2984).
        if crate::keys::binds_in_arms()
            && let Some(f) = v.value_call()
            && let Type::Function(_, ret, _, consts) = self.vars.tp(f).base()
            && !consts.ret_ref()
            && self.data.type_owns_droppable_anywhere(ret)
        {
            return Some(ret.without_deps());
        }
        let Value::Call(d, _) = v.unspan() else {
            return None;
        };
        let def = self.data.def(*d);
        if !matches!(def.def_type, DefType::Function)
            || def.name().starts_with("Op")
            || crate::use_analysis::is_projection_op(&self.data, *d)
            || !self.data.type_owns_droppable_anywhere(&def.returned)
        {
            return None;
        }
        // A generic's instance answers its list in a store of its own (loft#3554).
        if self.data.answers_unnamed_list(*d) {
            return Some(def.returned.clone());
        }
        let buffer = *Self::collect_hidden_ref_args(v.unspan(), &self.data).first()?;
        // The holder is typed as a bind of the call is (`t = one()`, `t = mk()`): a result the
        // callee declares as a view of its buffer (`-> vector<H>["__retbuf"]`) views the
        // caller's buffer, and one it declares free of deps (`-> H`) is the holder's own.
        if def.returned.depend().is_empty() {
            Some(def.returned.clone())
        } else {
            Some(self.vars.tp(buffer).depending(buffer))
        }
    }

    /// The holder type of a branch whose arms are fresh vectors (`len(if c { f() } else { g() })`,
    /// loft#2982): a view of every buffer an arm's call fills.  `None` where an arm is anything
    /// but such a call or `null`.
    fn rv_fresh_branch(&self, v: &Value) -> Option<Type> {
        match v.unspan() {
            Value::If(_, then, other) => {
                let arm = |n: &Value| match n.unspan() {
                    Value::Null => Some(None),
                    n => self.rv_fresh_arm(n).map(Some),
                };
                match (arm(then)?, arm(other)?) {
                    (Some(one), Some(two)) => {
                        let mut deps = one.depend();
                        deps.extend(two.depend());
                        Some(one.with_deps(&Deps::frame(deps)))
                    }
                    (one, other) => one.or(other),
                }
            }
            Value::Block(bl) if !is_statement_list(bl.name) || bl.operators.len() == 1 => {
                bl.operators.last().and_then(|l| self.rv_fresh_branch(l))
            }
            _ => None,
        }
    }

    fn rv_fresh_arm(&self, a: &Value) -> Option<Type> {
        match a.unspan() {
            Value::If(..) => self.rv_fresh_branch(a),
            Value::Block(bl) => bl.operators.last().and_then(|l| self.rv_fresh_arm(l)),
            a => self
                .rv_fresh_type(a)
                .filter(|tp| matches!(tp.base(), Type::Vector(_, _))),
        }
    }

    /// `for h in mk() { … }`: the walk's collection is a fresh value its `_vector_N` holder
    /// never releases.  It gets a hidden local around the whole `for`, which the holder then
    /// views as it views a bound local (`for h in r`), so it dies once the walk is done.
    fn rv_for_iterable(&mut self, op: &mut Value) {
        let Value::Block(bl) = op.unspan_mut() else {
            return;
        };
        let mut hoisted = None;
        if let Some(Value::Set(holder, value)) = bl.operators.first_mut().map(Value::unspan_mut)
            && self.vars.label(*holder).starts_with("_vector")
            && let Some(tp) = self.rv_fresh_type(value)
        {
            let held = self.create_unique("read", &tp);
            self.vars.mark_user_named(held);
            let call = std::mem::replace(value.as_mut(), Value::Var(held));
            let holder_tp = self.vars.tp(*holder).depending(held);
            self.vars.set_type(*holder, holder_tp);
            hoisted = Some(v_set(held, call));
        }
        let result = bl.result.clone();
        let from = usize::from(!bl.operators.is_empty());
        self.rv_list(&mut bl.operators[from..], &result);
        if let Some(bind) = hoisted {
            let walk = std::mem::replace(op, Value::Null);
            *op = v_block(vec![bind, walk], Type::Void, "read");
        }
    }
}

impl Parser {
    /// `@FR-H-Drop` (loft#3288) — declares `r`, which holds what a call answers while a part of it is
    /// read, in the innermost block that has every use of it, and answers whether there was one.
    /// The value lives as long as the name that borrows from it, so a hook it runs is run where that
    /// block ends.  Asked only of a type that runs a hook: nothing else shows where a value dies.
    pub(super) fn declared_in_its_block(&self, ls: &mut [Value], r: u16) -> bool {
        if self.first_pass || !self.data.type_owns_droppable_anywhere(self.vars.tp(r)) {
            return false;
        }
        // Whatever views the answer dies no later than it does.
        let mut names = vec![r];
        let mut at = 0;
        while at < names.len() {
            for v in 0..self.vars.next_var() {
                if !names.contains(&v) && self.vars.tp(v).depend().contains(&names[at]) {
                    names.push(v);
                }
            }
            at += 1;
        }
        declare_inside(ls, &names, r)
    }
}

/// Does `n` name one of `names`, itself or below?
fn names_any(n: &Value, names: &[u16]) -> bool {
    n.any_node(&mut |c| names.iter().any(|&v| c.names_var_here(v)))
}

/// Puts `r = null` in the innermost statement block under `ls` that names all of `names`; `false`
/// where only `ls` itself does.
fn declare_inside(ls: &mut [Value], names: &[u16], r: u16) -> bool {
    let mut users = ls.iter_mut().filter(|op| names_any(op, names));
    let (Some(only), None) = (users.next(), users.next()) else {
        return false;
    };
    declare_under(only, names, r)
}

fn declare_under(n: &mut Value, names: &[u16], r: u16) -> bool {
    match n {
        Value::Span(b) => declare_under(&mut b.1, names, r),
        Value::Block(bl) => {
            if declare_inside(&mut bl.operators, names, r) {
                return true;
            }
            if bl.result != Type::Void {
                return false;
            }
            let first = bl.operators.iter().position(|op| names_any(op, names));
            bl.operators
                .insert(first.unwrap_or(0), v_set(r, Value::Null));
            true
        }
        Value::Loop(bl) => declare_inside(&mut bl.operators, names, r),
        Value::Insert(ops) | Value::Call(_, ops) => declare_inside(ops, names, r),
        Value::CallRef(v, ops) => !names.contains(v) && declare_inside(ops, names, r),
        Value::Set(v, inner) => !names.contains(v) && declare_under(inner, names, r),
        Value::Return(inner) | Value::Drop(inner) => declare_under(inner, names, r),
        Value::If(test, t, f) => {
            let mut users = [test, t, f]
                .into_iter()
                .filter(|part| names_any(part, names));
            let (Some(only), None) = (users.next(), users.next()) else {
                return false;
            };
            declare_under(only, names, r)
        }
        // No statement block with an answer's holder stands in any other node.
        _ => false,
    }
}
