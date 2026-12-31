// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` (loft#3403) — a function that writes a closure to its `&` parameter answers it.
//!
//! `fn sets(l: &fn() -> integer, f: fn() -> integer) { l = fn() -> integer { f() }; }`: who releases
//! the closure `a` held before `sets(a, f)`, and what the new one shares with `f`, the caller
//! cannot see in a write that happens inside the call.  In `a = sets2(f)` it does: the bind
//! displaces the old closure, and the answer says what it was made over.  So a call of a function
//! that gives the parameter one value on every run, before anything reads it, is a bind of what a
//! twin of that function answers.
//!
//! A write on some paths only, or beside a read of the parameter, keeps the call as it is: what
//! `a` holds after it is a fact of the run.  `LOFT_NO_WRITTEN_ANSWER=1` keeps every call.

use crate::data::{Data, DefType, Deps, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// What the one write of the parameter gives it.
#[derive(Clone, Copy)]
enum Given {
    /// A closure built there, in the record local.
    Build(u16),
    /// The closure of the parameter with this variable, and the place of its argument in a call of
    /// the twin.
    Param(u16, usize),
    /// The closure a call made: whoever binds the answer owns it.
    Made,
    /// A call's answer that names no closure of its own, or a function that captures nothing.
    Call,
}

/// A function whose calls are such a bind: the attribute and the variable of its `&` parameter,
/// the statement that writes it, and what it writes.
#[derive(Clone, Copy)]
struct Writer {
    at: usize,
    var: u16,
    stmt: usize,
    given: Given,
}

/// Bind what each such call writes, in every function the scope pass has not settled.  A function
/// that hands its own `&` parameter to such a call is one itself once that call is a bind, so the
/// rounds go on while one changed a body.
pub(crate) fn bind_written(data: &mut Data) {
    if crate::env_once!(crate::keys::env_set("LOFT_NO_WRITTEN_ANSWER")) {
        return;
    }
    let mut left: Vec<(u32, Vec<u32>)> = Vec::new();
    let mut read = 0;
    let mut twins: HashMap<u32, (u32, Writer)> = HashMap::default();
    loop {
        // The first round reads every body, a later one the twins the round before it made.
        for d in read..data.definitions() {
            if matches!(data.def(d).def_type, DefType::Function) && !data.body(d).variables.done {
                let calls = writing_calls(data, d);
                if !calls.is_empty() {
                    left.push((d, calls));
                }
            }
        }
        read = data.definitions();
        let mut changed = false;
        for (caller, calls) in &left {
            changed |= bind_in(data, *caller, calls, &mut twins);
        }
        if !changed {
            return;
        }
    }
}

/// The functions `d` calls that have a closure as a `&` parameter.
fn writing_calls(data: &Data, d: u32) -> Vec<u32> {
    let mut calls: Vec<u32> = Vec::new();
    data.body(d).code.walk(&mut |n| {
        if let Value::Call(g, _) = n
            && !calls.contains(g)
            && data
                .def(*g)
                .attributes()
                .iter()
                .any(|a| links_a_closure(&a.typedef))
        {
            calls.push(*g);
        }
    });
    calls
}

fn bind_in(
    data: &mut Data,
    caller: u32,
    calls: &[u32],
    twins: &mut HashMap<u32, (u32, Writer)>,
) -> bool {
    for &g in calls {
        if !twins.contains_key(&g)
            && let Some(w) = writer(data, g)
        {
            let t = answering_twin(data, g, w);
            twins.insert(g, (t, w));
        }
    }
    let writers: HashMap<u32, (u32, Writer)> = calls
        .iter()
        .filter(|g| crate::variants::movable_callee(data, caller, **g))
        .filter_map(|g| twins.get(g).map(|t| (*g, *t)))
        .collect();
    if writers.is_empty() {
        return false;
    }
    let given: HashMap<u32, Given> = writers.values().map(|(t, w)| (*t, w.given)).collect();
    let mut code = std::mem::replace(&mut data.bodies[caller as usize].code, Value::Null);
    let stack = data.def_nr("OpCreateStack");
    let apart = names_apart(
        &mut code,
        &mut data.bodies[caller as usize].variables,
        &writers,
        stack,
    );
    let changed = Bind {
        vars: &data.body(caller).variables,
        stack,
        writers: &writers,
        apart: &apart,
    }
    .statements(&mut code);
    let def_body = &mut data.bodies[caller as usize];
    if changed {
        retype(&code, &given, &mut def_body.variables);
    }
    def_body.code = code;
    changed
}

/// A closure that is there: a nullable one keeps its call, whose answer says nothing of a null.
fn is_closure(t: &Type) -> bool {
    !t.is_optional() && matches!(t.base(), Type::Function(..))
}

fn links_a_closure(t: &Type) -> bool {
    !t.is_optional() && matches!(t.base(), Type::RefVar(inner) if is_closure(inner))
}

fn mentions(n: &Value, v: u16) -> bool {
    n.any_node(&mut |c| c.names_var_here(v))
}

/// Is `g` such a function?  No for one no caller may take a twin of.
fn writer(data: &Data, g: u32) -> Option<Writer> {
    let def = data.def(g);
    let def_body = data.body(g);
    if !crate::variants::movable_callee(data, g, g)
        || !matches!(def.def_type, DefType::Function)
        || *def.returned().base() != Type::Void
    {
        return None;
    }
    let Value::Block(body) = &def_body.code else {
        return None;
    };
    def.attributes().iter().enumerate().find_map(|(at, a)| {
        if a.hidden || !links_a_closure(&a.typedef) {
            return None;
        }
        let var = def_body.variables.var(a.var_name());
        let stmt = body.operators.iter().position(|o| mentions(o, var))?;
        let Value::Set(to, rhs) = body.operators[stmt].unspan() else {
            return None;
        };
        let leaves = |o: &Value| o.any_node(&mut |n| matches!(n, Value::Return(_)));
        if *to != var
            || mentions(rhs, var)
            || body.operators[..=stmt].iter().any(leaves)
            || body.operators[stmt + 1..].iter().any(|o| mentions(o, var))
        {
            return None;
        }
        let given = given(data, def, def_body, at, rhs)?;
        Some(Writer {
            at,
            var,
            stmt,
            given,
        })
    })
}

/// What the value `rhs` gives, `None` where the text leaves it open.  `at` is the attribute of the
/// `&` parameter, which the twin does without.
fn given(
    data: &Data,
    def: &crate::data::Definition,
    def_body: &crate::data::Body,
    at: usize,
    rhs: &Value,
) -> Option<Given> {
    let vars = &def_body.variables;
    match rhs.unspan() {
        Value::Block(b) if b.name == "fn_ref_with_closure" => {
            match b.operators.last().map(Value::unspan) {
                Some(Value::FnRef(_, record, _)) if *record != u16::MAX => {
                    Some(Given::Build(*record))
                }
                _ => None,
            }
        }
        // A call that hands on the closure it was given, and that closure's name.
        Value::Block(b) if b.name == "given closure" => {
            given(data, def, def_body, at, b.operators.last()?)
        }
        Value::Var(v) if is_closure(vars.tp(*v)) => {
            let mut values: Vec<&Value> = Vec::new();
            def_body.code.walk(&mut |n| {
                if let Value::Set(t, value) = n
                    && t == v
                    && !matches!(value.unspan(), Value::Null)
                {
                    values.push(value);
                }
            });
            if vars.is_argument(*v) {
                let name = vars.name(*v);
                let q = def.attributes().iter().position(|a| a.name == name)?;
                return values
                    .is_empty()
                    .then_some(Given::Param(*v, q - usize::from(q > at)));
            }
            // The one closure of a local, which is no second name itself.
            match values.as_slice() {
                [one] if !matches!(one.unspan(), Value::Var(_)) && !vars.is_captured(*v) => {
                    given(data, def, def_body, at, one)
                }
                _ => None,
            }
        }
        Value::Call(g, args) if matches!(data.def(*g).returned().base(), Type::Function(..)) => {
            // A call may answer a closure it was given: that one has another owner.
            let mut asked = crate::fxhash::FxHashSet::default();
            let gives = crate::closure_copy::gives(data, *g, &mut asked);
            match gives.params.as_slice() {
                [] if makes_a_closure(data.def(*g).returned()) => Some(Given::Made),
                [] => Some(Given::Call),
                [p] if !gives.own && !gives.captured => match args.get(usize::from(*p))?.unspan() {
                    of @ Value::Var(_) => given(data, def, def_body, at, of),
                    _ => None,
                },
                _ => None,
            }
        }
        Value::Int(_) => Some(Given::Call),
        _ => None,
    }
}

/// Does a function of this return type hand out a closure whose record it, or a callee, made?
fn makes_a_closure(returned: &Type) -> bool {
    returned.depend().iter().any(|d| d & 0x8000 != 0)
}

/// The twin of `g` that answers what `g` writes: without the parameter, which stays in its table
/// as a local nothing mentions.
fn answering_twin(data: &mut Data, g: u32, w: Writer) -> u32 {
    let name = format!("{}@wa{}", data.def(g).name, w.at);
    // An earlier file of the program may have made it.
    let made = |t: &u32| data.def(*t).name == name && data.def(*t).source == data.def(g).source;
    if let Some(t) = (0..data.definitions()).find(made) {
        return t;
    }
    let t = data.add_ir_twin(
        g,
        crate::twins::Assumption::Variant("written answer"),
        &name,
        "a closure written to a `&` parameter is answered (loft#3403)",
    );
    let mut def = data.definitions[t as usize].clone();
    let mut def_body = data.bodies[t as usize].clone();
    let Type::RefVar(inner) = def.attributes[w.at].typedef.base().clone() else {
        return t;
    };
    let returned = match w.given {
        Given::Build(record) => inner.with_deps(&Deps::callee_frame1(record)),
        Given::Made => inner.with_deps(&Deps::callee_frame_seen()),
        Given::Param(..) | Given::Call => inner.without_deps(),
    };
    let held = match w.given {
        Given::Build(v) | Given::Param(v, _) => inner.with_deps(&Deps::frame1(v)),
        Given::Made => inner.with_deps(&Deps::callee_frame_seen()),
        Given::Call => inner.without_deps(),
    };
    if let Value::Block(body) = &mut def_body.code {
        let last = w.stmt + 1 == body.operators.len();
        if let Value::Set(_, rhs) = body.operators[w.stmt].unspan_mut() {
            let value = std::mem::replace(rhs.as_mut(), Value::Null);
            if last {
                body.operators[w.stmt] = Value::Return(Box::new(value));
            } else {
                // No name of the program's is spelled with a space.
                let own = def_body.variables.add_temp_var("written closure", &held);
                body.operators[w.stmt] = Value::Set(own, Box::new(value));
                for o in &mut body.operators[w.stmt + 1..] {
                    o.map_nodes(&mut |n| {
                        if let Value::Return(v) = n {
                            **v = Value::Var(own);
                        }
                    });
                }
                body.operators
                    .push(Value::Return(Box::new(Value::Var(own))));
            }
        }
        body.result = match w.given {
            Given::Build(_) => inner.with_deps(&Deps::callee_frame_seen()),
            Given::Param(..) | Given::Made | Given::Call => returned.clone(),
        };
    }
    def.returned = returned;
    def.attributes.remove(w.at);
    def.attr_names.clear();
    for (i, a) in def.attributes.iter().enumerate() {
        def.attr_names.insert(a.name.clone(), i);
    }
    if def.returned_ref_param != u16::MAX && usize::from(def.returned_ref_param) > w.at {
        def.returned_ref_param -= 1;
    }
    def_body.variables.drop_argument(w.var);
    data.definitions[t as usize] = def;
    data.bodies[t as usize] = def_body;
    t
}

struct Bind<'a> {
    vars: &'a Function,
    stack: u32,
    writers: &'a HashMap<u32, (u32, Writer)>,
    /// The names [`names_apart`] made.
    apart: &'a [u16],
}

/// What a call writes to a local that a closure captures, `wt(g); h = fn() { g() }`, gets a name of
/// its own from the call on: the local keeps the closure it was given first, and lets go of it where
/// it ends.  The list that gives the local its first closure holds every mention of it.
/// `LOFT_NO_WRITTEN_NAME=1` keeps the one name.
fn names_apart(
    code: &mut Value,
    vars: &mut Function,
    writers: &HashMap<u32, (u32, Writer)>,
    stack: u32,
) -> Vec<u16> {
    let mut made = Vec::new();
    if crate::env_once!(crate::keys::env_set("LOFT_NO_WRITTEN_NAME")) {
        return made;
    }
    let mut written: Vec<u16> = Vec::new();
    code.walk(&mut |n| {
        if let Some(v) = written_local(n, writers, stack)
            && vars.is_captured(v)
            && !vars.is_argument(v)
            && is_closure(vars.tp(v))
            && !written.contains(&v)
        {
            written.push(v);
        }
    });
    for v in written {
        let mut all = 0;
        code.walk(&mut |n| all += usize::from(n.names_var_here(v)));
        let mut now = v;
        while let Some(next) = name_apart(code, now, all, vars, writers, stack) {
            made.push(next);
            all = 0;
            code.walk(&mut |n| all += usize::from(n.names_var_here(next)));
            now = next;
        }
    }
    made
}

/// The local a statement `n` hands to a function that writes a closure to it.
fn written_local(n: &Value, writers: &HashMap<u32, (u32, Writer)>, stack: u32) -> Option<u16> {
    let Value::Call(g, args) = n.unspan() else {
        return None;
    };
    let (_, w) = writers.get(g)?;
    let Value::Call(op, of) = args.get(w.at)?.unspan() else {
        return None;
    };
    match of.first()?.unspan() {
        Value::Var(v) if *op == stack => Some(*v),
        _ => None,
    }
}

/// The first such call of `v` after the one, or the bind, that gives it a closure, in the list that holds all its `all` mentions, from which on another
/// local stands in its place.
fn name_apart(
    n: &mut Value,
    v: u16,
    all: usize,
    vars: &mut Function,
    writers: &HashMap<u32, (u32, Writer)>,
    stack: u32,
) -> Option<u16> {
    let ops = match n.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => &mut b.operators,
        Value::Insert(ops) => ops,
        other => {
            let mut found = None;
            other.for_each_child_mut(&mut |c| {
                if found.is_none() {
                    found = name_apart(c, v, all, vars, writers, stack);
                }
            });
            return found;
        }
    };
    let mut here = 0;
    for o in ops.iter() {
        o.walk(&mut |n| here += usize::from(n.names_var_here(v)));
    }
    let first = ops.iter().position(|o| mentions(o, v))?;
    // A name made here begins with the call that gives it its closure.
    let given = matches!(ops[first].unspan(), Value::Set(x, rhs) if *x == v && !mentions(rhs, v))
        || written_local(&ops[first], writers, stack) == Some(v);
    let at = (first + 1..ops.len()).find(|&i| written_local(&ops[i], writers, stack) == Some(v));
    let (Some(at), true, true) = (at, given, here == all) else {
        return ops
            .iter_mut()
            .find_map(|o| name_apart(o, v, all, vars, writers, stack));
    };
    let next = vars.copy_variable(v);
    vars.set_captured(next);
    for o in &mut ops[at..] {
        super::loop_names::rename_all(o, v, next);
    }
    Some(next)
}

impl Bind<'_> {
    /// Rewrite the calls of `n`, each a statement: a function that answers nothing is no value.
    fn statements(&self, n: &mut Value) -> bool {
        let mut changed = false;
        n.for_each_child_mut(&mut |c| changed |= self.statements(c));
        let Value::Call(g, args) = n else {
            return changed;
        };
        let Some((twin, w)) = self.writers.get(g) else {
            return changed;
        };
        let Some(to) = args.get(w.at).and_then(|a| self.place(a)) else {
            return changed;
        };
        let mut rest = args.clone();
        rest.remove(w.at);
        if rest.iter().any(|a| mentions(a, to)) {
            return changed;
        }
        *n = Value::Set(to, Box::new(Value::Call(*twin, rest)));
        true
    }

    /// The fn local, or the caller's own `&` parameter, that `arg` lends.
    fn place(&self, arg: &Value) -> Option<u16> {
        let v = match arg.unspan() {
            Value::Call(op, of) if *op == self.stack => match of.first()?.unspan() {
                Value::Var(v) => *v,
                _ => return None,
            },
            Value::Var(v) if links_a_closure(self.vars.tp(*v)) && self.vars.is_argument(*v) => *v,
            _ => return None,
        };
        let closure = is_closure(self.vars.tp(v))
            || (links_a_closure(self.vars.tp(v)) && self.vars.is_argument(v));
        (closure && (!self.vars.is_captured(v) || self.apart.contains(&v))).then_some(v)
    }
}

/// A local's type says whose closure it holds after its last bind, as for one the text writes.
fn retype(code: &Value, given: &HashMap<u32, Given>, vars: &mut Function) {
    let mut last: Vec<(u16, &Value)> = Vec::new();
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n {
            last.retain(|(to, _)| to != v);
            last.push((*v, rhs.unspan()));
            // Whatever closure the name was given elsewhere, here it holds the twin's.
            if matches!(rhs.unspan(), Value::Call(g, _) if given.contains_key(g)) {
                vars.note_fn_lambda(*v, None);
            }
        }
    });
    for (to, rhs) in last {
        let Value::Call(g, args) = rhs else {
            continue;
        };
        let Some(given) = given.get(g) else {
            continue;
        };
        if !is_closure(vars.tp(to)) {
            continue;
        }
        let deps = match given {
            Given::Build(_) | Given::Made => Some(Deps::callee_frame_seen()),
            Given::Param(_, at) => match args[*at].unspan() {
                Value::Var(f) => Some(Deps::frame1(*f)),
                _ => None,
            },
            Given::Call => None,
        };
        let tp = vars.tp(to);
        let tp = deps.map_or_else(|| tp.without_deps(), |d| tp.with_deps(&d));
        vars.set_type(to, tp);
    }
}
