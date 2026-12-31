// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#2929, `@FR-L-CapOwn` — the caller's copy of a closure a factory made.  `f = made(4);
//! either(c, f)()`, where `either` answers its argument on one path and a closure of its own on
//! another: the answer has no name, and who lets go of it is a fact of the run.  Handed a copy,
//! the callee owns it (`variants`), and the answer is the caller's on every path.
//!
//! The copy is a function made from the factory, `<key>@cc`: it takes the closure, copies the
//! struct and vector stores its record owns, reads its plain captures across, and builds the
//! factory's own lambda over them.  It is taken only where no program can tell a copy from the
//! original (`@FR-L-CapHeap` shares what a closure captured): the lambda writes none of its captures
//! and hands none out, the factory's frame is gone, and what it captured runs no hook.
//! `LOFT_NO_LENT_CLOSURE_COPY=1` hands over the closure itself.

use crate::data::{Attribute, Block, Data, DefType, Deps, Type, Value, is_scalar, v_set};
use crate::fxhash::FxHashSet as HashSet;
use crate::variables::Function;

const SUFFIX: &str = "@cc";

pub(crate) fn off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_LENT_CLOSURE_COPY").is_some())
}

/// Is `d` the function that copies a factory's closure?  What it answers is the caller's: it reads
/// the closure it is lent and keeps nothing of it.
pub(crate) fn is_copier(data: &Data, d: u32) -> bool {
    data.def(d).name.ends_with(SUFFIX)
}

fn is_fn(tp: &Type) -> bool {
    matches!(tp.base(), Type::Function(..))
}

/// What a function value may be: a closure made for it, and the parameters it may be itself.
#[derive(Default)]
pub(crate) struct Gives {
    pub(crate) own: bool,
    pub(crate) params: Vec<u16>,
    /// One the function itself captured.
    pub(crate) captured: bool,
}

/// The block that reads a function value out of a record: a closure's capture, or a struct's field.
pub(crate) const FIELD_READ: &str = "fn_ref_field_read";

/// Is `n` the read of a closure the lambda with variables `f` captured?
fn reads_capture(f: &Function, n: &Value) -> bool {
    matches!(n.unspan(), Value::Block(b) if b.name == FIELD_READ
        && matches!(b.operators.last().map(Value::unspan), Some(Value::Call(_, args))
            if matches!(args.first().map(Value::unspan), Some(Value::Var(v))
                if f.is_argument(*v) && f.name(*v) == "__closure")))
}

/// The values `n` may yield, a branch arm by arm; an arm that returns yields none.
pub(crate) fn arms<'a>(n: &'a Value, out: &mut Vec<&'a Value>) {
    let u = n.unspan();
    match u {
        Value::If(_, t, e) => {
            arms(t, out);
            arms(e, out);
        }
        Value::Block(b) if b.name != "fn_ref_with_closure" && b.name != FIELD_READ => {
            if let Some(l) = b.operators.last() {
                arms(l, out);
            }
        }
        Value::Insert(items) => {
            if let Some(l) = items.last() {
                arms(l, out);
            }
        }
        Value::Return(_) => {}
        _ => out.push(u),
    }
}

/// Every value an exit of function `g` answers.
fn answers(data: &Data, g: u32) -> Vec<&Value> {
    let mut out = Vec::new();
    let body = data.body(g).code();
    body.walk(&mut |n| {
        if let Value::Return(inner) = n {
            arms(inner, &mut out);
        }
    });
    arms(body, &mut out);
    out
}

/// The values `v` is assigned in `n`.
fn given_to(n: &Value, v: u16) -> Vec<&Value> {
    let mut out = Vec::new();
    n.walk(&mut |x| {
        if let Value::Set(var, inner) = x
            && *var == v
        {
            arms(inner, &mut out);
        }
    });
    out
}

/// What function `g` answers, through the calls its own exits make.  A function met again on the
/// way adds nothing its other exits do not.
pub(crate) fn gives(data: &Data, g: u32, asked: &mut HashSet<u32>) -> Gives {
    let mut out = Gives::default();
    let d = data.def(g);
    let d_body = data.body(g);
    if !matches!(d.def_type, DefType::Function)
        || d_body.code == Value::Null
        || !is_fn(d.returned())
        || !asked.insert(g)
    {
        return out;
    }
    let mut seen = HashSet::default();
    for a in answers(data, g) {
        value_gives(data, &d_body.variables, d_body.code(), a, asked, &mut seen, &mut out);
    }
    // The places of the arguments: a twin that dropped a parameter keeps the variables' numbers.
    for p in &mut out.params {
        let name = d_body.variables.name(*p);
        if let Some(at) = d.attributes().iter().position(|a| a.name == name) {
            *p = u16::try_from(at).unwrap_or(*p);
        }
    }
    out
}

/// The closure record of each lambda an exit of function `g` answers, itself or by a local's name.
pub(crate) fn answered_records(data: &Data, g: u32) -> Vec<u32> {
    let d = data.def(g);
    let d_body = data.body(g);
    let record_of = |l: i32| u32::try_from(l).ok().map(|l| data.def(l).closure_record());
    let mut names = HashSet::default();
    let mut todo = answers(data, g);
    let mut out = Vec::new();
    while let Some(n) = todo.pop() {
        match n.unspan() {
            Value::Var(v) if !d_body.variables.is_argument(*v) && names.insert(*v) => {
                for x in given_to(d_body.code(), *v) {
                    arms(x, &mut todo);
                }
            }
            Value::FnRef(l, var, _) if *var != u16::MAX => out.extend(record_of(*l)),
            Value::Block(b) if b.name == "fn_ref_with_closure" => {
                if let Some(Value::FnRef(l, var, _)) = b.operators.last().map(Value::unspan)
                    && *var != u16::MAX
                {
                    out.extend(record_of(*l));
                }
            }
            _ => {}
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The calls whose answer an exit of function `g` answers, itself or by a local's name.
pub(crate) fn answering_calls(data: &Data, g: u32) -> Vec<(u32, &[Value])> {
    let d = data.def(g);
    let d_body = data.body(g);
    let mut names = HashSet::default();
    let mut todo = answers(data, g);
    let mut out = Vec::new();
    while let Some(n) = todo.pop() {
        match n.unspan() {
            Value::Var(v) if !d_body.variables.is_argument(*v) && names.insert(*v) => {
                for x in given_to(d_body.code(), *v) {
                    arms(x, &mut todo);
                }
            }
            Value::Call(f, args) => out.push((*f, args.as_slice())),
            // Every other value is no call: a closure built here, a name of the caller's, null.
            _ => {}
        }
    }
    out
}

/// Is `v` given a value anywhere in function `g`?
pub(crate) fn is_given(data: &Data, g: u32, v: u16) -> bool {
    !given_to(data.body(g).code(), v).is_empty()
}

/// The one lambda that the values given to the local `v` in `d` are closures of: built there, or
/// answered by a function whose every exit answers a closure of that lambda.
pub(crate) fn known_lambda(data: &Data, d: u32, v: u16) -> Option<u32> {
    let def = data.def(d);
    let def_body = data.body(d);
    if def_body.variables.is_argument(v) {
        return None;
    }
    let mut todo: Vec<(u32, &Value)> = Vec::new();
    let mut leaves = Vec::new();
    for x in given_to(def_body.code(), v) {
        arms(x, &mut leaves);
    }
    todo.extend(leaves.into_iter().map(|l| (d, l)));
    let mut names = HashSet::default();
    let mut asked = HashSet::default();
    let mut found = None;
    while let Some((at, n)) = todo.pop() {
        let mut built = |l: i32| {
            let l = u32::try_from(l).ok()?;
            (*found.get_or_insert(l) == l).then_some(())
        };
        match n.unspan() {
            Value::FnRef(l, var, _) if *var != u16::MAX => built(*l)?,
            Value::Block(b) if b.name == "fn_ref_with_closure" => {
                match b.operators.last()?.unspan() {
                    Value::FnRef(l, var, _) if *var != u16::MAX => built(*l)?,
                    _ => return None,
                }
            }
            Value::Var(x) if !data.body(at).variables.is_argument(*x) => {
                if names.insert((at, *x)) {
                    let mut more = Vec::new();
                    for y in given_to(data.body(at).code(), *x) {
                        arms(y, &mut more);
                    }
                    todo.extend(more.into_iter().map(|l| (at, l)));
                }
            }
            Value::Call(g, _) => {
                if asked.insert(*g) {
                    let more = answers(data, *g);
                    if more.is_empty() {
                        return None;
                    }
                    todo.extend(more.into_iter().map(|l| (*g, l)));
                }
            }
            // A name with no closure is no value to call: the call of a null answers null.
            Value::Null => {}
            _ => return None,
        }
    }
    found
}

/// The function a call of the local `v` reaches, where every value given to `v` in `d` is that one.
pub(crate) fn known_target(data: &Data, d: u32, v: u16) -> Option<u32> {
    let def = data.def(d);
    let def_body = data.body(d);
    if def_body.variables.is_argument(v) {
        return None;
    }
    let mut leaves = Vec::new();
    for x in given_to(def_body.code(), v) {
        arms(x, &mut leaves);
    }
    let mut found = None;
    for l in leaves {
        match l.unspan() {
            Value::Null => {}
            Value::FnRef(f, u16::MAX, _) | Value::Int(f) => {
                let f = u32::try_from(*f).ok()?;
                if found.is_some_and(|g| g != f) {
                    return None;
                }
                found = Some(f);
            }
            _ => return None,
        }
    }
    found
}

/// The locals and parameters whose closure the value `n` may be: a name as it stands, at the end of
/// a block, in an arm of a branch, or handed back by a call.
pub(crate) fn names_answered(data: &Data, n: &Value) -> Vec<u16> {
    let mut leaves = Vec::new();
    arms(n, &mut leaves);
    let mut out = Vec::new();
    for leaf in leaves {
        match leaf.unspan() {
            Value::Var(v) => out.push(*v),
            Value::Call(g, args) => {
                for p in gives(data, *g, &mut HashSet::default()).params {
                    if let Some(a) = args.get(p as usize) {
                        out.extend(names_answered(data, a));
                    }
                }
            }
            _ => {}
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

pub(crate) fn value_gives(
    data: &Data,
    f: &Function,
    body: &Value,
    n: &Value,
    asked: &mut HashSet<u32>,
    seen: &mut HashSet<u16>,
    out: &mut Gives,
) {
    match n.unspan() {
        Value::Var(v) if f.is_argument(*v) => {
            if !out.params.contains(v) {
                out.params.push(*v);
            }
        }
        Value::Var(v) => {
            if seen.insert(*v) {
                for x in given_to(body, *v) {
                    value_gives(data, f, body, x, asked, seen, out);
                }
            }
        }
        Value::FnRef(_, var, _) => out.own |= *var != u16::MAX,
        Value::Block(b) if b.name == FIELD_READ => out.captured |= reads_capture(f, n),
        // A function value answers a closure of its own (`Parser::check_given_answers`).
        Value::Block(_) | Value::CallRef(..) => out.own = true,
        Value::Call(g, args) => {
            let of = gives(data, *g, asked);
            out.own |= of.own;
            for p in of.params {
                let mut ls = Vec::new();
                if let Some(a) = args.get(p as usize) {
                    arms(a, &mut ls);
                }
                for l in ls {
                    value_gives(data, f, body, l, asked, seen, out);
                }
            }
        }
        _ => {}
    }
}

/// May an argument of a call at one of `params` be a closure a call made for it?
pub(crate) fn args_give_own(data: &Data, f: &Function, args: &[Value], params: &[u16]) -> bool {
    let mut out = Gives::default();
    for p in params {
        let mut ls = Vec::new();
        if let Some(a) = args.get(*p as usize) {
            arms(a, &mut ls);
        }
        for l in ls {
            if matches!(l, Value::Call(..)) {
                let (mut asked, mut seen) = (HashSet::default(), HashSet::default());
                value_gives(data, f, &Value::Null, l, &mut asked, &mut seen, &mut out);
            }
        }
    }
    out.own
}

/// The build a factory answers: the lambda, the record's local, and the captures put in it.
struct Build {
    lambda: u32,
    record: u16,
    tp: Type,
    /// Each `OpSet*(record, offset, …, value)`: the operator and its operands.
    fills: Vec<(u32, Vec<Value>)>,
}

/// The one closure `g` builds and answers, where a copy of it can be made and cannot be told from
/// it.
fn factory(data: &Data, g: u32) -> Option<Build> {
    let d = data.def(g);
    let d_body = data.body(g);
    if !matches!(d.def_type, DefType::Function)
        || d_body.code == Value::Null
        || d.is_copied_body()
        || !is_fn(d.returned())
    {
        return None;
    }
    let body = d_body.code();
    let given = answers(data, g);
    // One build in the whole body, so no second closure writes what this one holds.
    let [Value::Block(block)] = given[..] else {
        return None;
    };
    if closures_in(data, body) != 1 {
        return None;
    }
    let out = built(data, block)?;
    (copied_unseen(data, out.lambda)
        && out
            .fills
            .iter()
            .all(|(set, args)| can_copy(data, &d_body.variables, body, *set, args)))
    .then_some(out)
}

/// The closures of `n`: its builds, and its calls that answer a function value.
fn closures_in(data: &Data, n: &Value) -> usize {
    let mut k = 0;
    n.walk(&mut |x| {
        k += usize::from(match x {
            Value::FnRef(..) | Value::CallRef(..) => true,
            Value::Call(d, _) => is_fn(data.def(*d).returned()),
            _ => false,
        });
    });
    k
}

fn built(data: &Data, b: &Block) -> Option<Build> {
    if b.name != "fn_ref_with_closure" {
        return None;
    }
    let Value::FnRef(lambda, record, tp) = b.operators.last()?.unspan() else {
        return None;
    };
    if *lambda < 0 || *record == u16::MAX {
        return None;
    }
    let fills = b
        .operators
        .iter()
        .filter_map(|o| match o.unspan() {
            Value::Call(set, args)
                if args.len() > 2
                    && matches!(args[0].unspan(), Value::Var(v) if v == record)
                    && data.def(*set).name().starts_with("OpSet") =>
            {
                Some((*set, args.clone()))
            }
            _ => None,
        })
        .collect();
    Some(Build {
        lambda: *lambda as u32,
        record: *record,
        tp: (**tp).clone(),
        fills,
    })
}

/// Can nobody tell a copy of `lambda`'s closure from the closure?
fn copied_unseen(data: &Data, lambda: u32) -> bool {
    let returned = data.def(lambda).returned();
    (scalar(returned) || matches!(returned.base(), Type::Void))
        && crate::use_analysis::only_reads_captures(data, lambda)
}

fn scalar(tp: &Type) -> bool {
    is_scalar(tp) || matches!(tp.base(), Type::Text(_))
}

/// Does a value of `tp` lie whole in the store that holds it, with no hook to run at a copy or a
/// release?  A type met again answers with its first meeting.  Every kind not named holds a handle, a key order or a function: no.
fn plain(data: &Data, tp: &Type, seen: &mut HashSet<u32>) -> bool {
    match tp.base() {
        Type::Vector(inner, _) => plain(data, inner, seen),
        Type::Reference(n, _) => {
            let d = data.def(*n);
            !d.attributes().is_empty()
                && data.drop_cascade_nr(*n) == u32::MAX
                && crate::lease::copy_cascade_nr(data, *n) == u32::MAX
                && (!seen.insert(*n)
                    || d.attributes().iter().all(|a| {
                        // A method is a field that holds nothing.
                        matches!(a.typedef.base(), Type::Routine(_))
                            || plain(data, &a.typedef, seen)
                    }))
        }
        _ => scalar(tp),
    }
}

/// The operator that reads what `set` writes in a record; `None` where a copy declines the slot.
fn getter(data: &Data, set: u32) -> Option<u32> {
    let kind = data.def(set).name().strip_prefix("OpSet")?;
    if kind == "DbRef" {
        return None;
    }
    let get = data.def_nr(&format!("OpGet{kind}"));
    (get != u32::MAX && data.def(get).attributes().len() + 1 == data.def(set).attributes().len())
        .then_some(get)
}

/// The read of its backing record's one field that vector local `x` is given, where `body` gives
/// it nothing else: the read's operator, the record's local, and the operands after it.
fn backing(data: &Data, body: &Value, x: u16) -> Option<(u32, u16, Vec<Value>)> {
    let [Value::Call(op, args)] = given_to(body, x)[..] else {
        return None;
    };
    if data.def(*op).name() != "OpGetField" || !matches!(args[1].unspan(), Value::Int(0)) {
        return None;
    }
    let Value::Var(v) = args[0].unspan() else {
        return None;
    };
    Some((*op, *v, args[1..].to_vec()))
}

/// Can a capture put in the record by `set` be copied: a plain value, or a local of the factory's
/// own whose store holds plain values?
fn can_copy(data: &Data, f: &Function, body: &Value, set: u32, args: &[Value]) -> bool {
    if data.def(set).name() != "OpSetDbRef" {
        return getter(data, set).is_some();
    }
    let Value::Var(x) = args[2].unspan() else {
        return false;
    };
    // A view of another value is that value's to write.
    // @FR-O-Proxy asks copy: a borrow found here keeps the closure shared; nothing is freed.
    let own = |v: u16| {
        !f.is_argument(v)
            && f.tp(v).depend().is_empty()
            && plain(data, f.tp(v), &mut HashSet::default())
    };
    match f.tp(*x).base() {
        Type::Reference(..) => own(*x),
        Type::Vector(..) => {
            backing(data, body, *x).is_some_and(|(_, v, _)| f.tp(*x).depend() == [v] && own(v))
        }
        _ => false,
    }
}

/// The function that copies the closure `g` answers, made at its first use and added to `made`.
/// `like` is a parameter of the closure's type: the copier's own is one.
fn copier(data: &mut Data, g: u32, like: &Attribute, made: &mut Vec<u32>) -> Option<u32> {
    let name = format!("{}{SUFFIX}", data.def(g).name);
    if let Some(t) = made
        .iter()
        .copied()
        .chain(0..data.definitions())
        .find(|&t| data.def(t).name == name && data.def(t).source == data.def(g).source)
    {
        return Some(t);
    }
    let of = factory(data, g)?;
    let t = data.add_variant_fn(g, &name, "a copy of a factory's closure (loft#2929)");
    fill_copier(data, t, g, &of, like);
    made.push(t);
    Some(t)
}

fn record_type(data: &Data, tp: &Type) -> Value {
    match tp.base() {
        Type::Reference(n, _) => Value::Int(i32::from(data.def(*n).known_type())),
        _ => Value::Int(-1),
    }
}

fn fill_copier(data: &mut Data, copier: u32, factory: u32, of: &Build, like: &Attribute) {
    let src = data.def(factory);
    let src_body = data.body(factory);
    let sf = &src_body.variables;
    let body = src_body.code();
    let mut f = Function::new(&data.def(copier).name, &sf.file);
    // No name of the program's is spelled with a space.
    let arg_name = "copied closure";
    let arg_type = like.typedef.without_deps();
    let from = f.add_temp_var(arg_name, &arg_type);
    f.become_argument(from);
    let rec = f.add_named_as(sf, of.record, &sf.tp(of.record).without_deps());
    let op = |name: &str, args: Vec<Value>| Value::Call(data.def_nr(name), args);
    let record = op("OpFnRefClosure", vec![Value::Var(from)]);
    let mint = |v: u16, kt: Value| op("OpDatabase", vec![Value::Var(v), kt]);
    let mut first = vec![v_set(rec, Value::Null)];
    let mut stores = Vec::new();
    let mut build = vec![
        v_set(rec, Value::Null),
        mint(rec, record_type(data, sf.tp(of.record))),
    ];
    for (set, args) in &of.fills {
        if let Some(get) = getter(data, *set) {
            // The getter's operands are the setter's but its value.
            let slot = &args[1..args.len() - 1];
            let mut read = vec![record.clone()];
            read.extend_from_slice(slot);
            let mut put = vec![Value::Var(rec)];
            put.extend_from_slice(slot);
            put.push(Value::Call(get, read));
            build.push(Value::Call(*set, put));
            continue;
        }
        let Value::Var(x) = args[2].unspan() else {
            continue;
        };
        let held = op("OpGetDbRef", vec![record.clone(), args[1].clone()]);
        let (store, c, kt);
        if let Some((field, v, rest)) = backing(data, body, *x) {
            store = f.add_named_as(sf, v, &sf.tp(v).without_deps());
            c = f.add_named_as(sf, *x, &sf.tp(*x).with_deps(&Deps::frame1(store)));
            kt = record_type(data, sf.tp(v));
            first.push(v_set(store, Value::Null));
            stores.push(mint(store, kt.clone()));
            let mut read = vec![Value::Var(store)];
            read.extend(rest);
            stores.push(v_set(c, Value::Call(field, read)));
        } else {
            c = f.add_named_as(sf, *x, &sf.tp(*x).without_deps());
            store = c;
            kt = record_type(data, sf.tp(*x));
            stores.push(v_set(c, Value::Null));
            stores.push(mint(c, kt.clone()));
        }
        // A vector's main record starts at its one field, so the slot names the record.
        stores.push(op("OpCopyRecord", vec![held, Value::Var(store), kt]));
        f.set_captured(c);
        build.push(Value::Call(
            *set,
            vec![Value::Var(rec), args[1].clone(), Value::Var(c)],
        ));
    }
    build.push(Value::FnRef(of.lambda as i32, rec, Box::new(of.tp.clone())));
    // The answer owns a record of this frame: the note a caller reads.
    let returned = src.returned().with_deps(&Deps::callee_frame1(rec));
    first.extend(stores);
    first.push(crate::data::v_block(
        build,
        returned.clone(),
        "fn_ref_with_closure",
    ));
    let code = crate::data::v_block(first, returned.clone(), "block");
    let mut p = like.clone();
    p.name = arg_name.to_string();
    p.name_made = true;
    p.typedef = arg_type;
    let def = &mut data.definitions[copier as usize];
    let def_body = &mut data.bodies[copier as usize];
    def.attr_names.clear();
    def.attr_names.insert(p.name.clone(), 0);
    def.attributes = vec![p];
    def_body.variables = f;
    def.returned = returned;
    def_body.code = code;
}

/// The caller whose arguments are copied: its number, and copies of its variables and body.
pub(crate) struct Caller<'a> {
    pub(crate) nr: u32,
    pub(crate) vars: &'a Function,
    pub(crate) body: &'a Value,
}

/// The factory whose closure local `v` holds wherever it is read: every value it is given is an
/// answer of that one function, and no link to it is made.
fn factory_of(
    data: &Data,
    cx: &Caller,
    v: u16,
    in_reach: &dyn Fn(&Data, u32) -> bool,
    asked: &mut Vec<u16>,
) -> Option<u32> {
    if v >= cx.vars.count() || cx.vars.is_argument(v) || !is_fn(cx.vars.tp(v)) {
        return None;
    }
    let linked = cx.body.any_node(&mut |n| {
        matches!(n, Value::Call(d, args)
            if matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == v)
                && matches!(data.def(*d).name(), "OpCreateStack" | "OpVarRef"))
    });
    if linked {
        return None;
    }
    let mut g = None;
    for x in given_to(cx.body, v) {
        let d = match x {
            Value::Call(d, _) => *d,
            // `g = f`: the closure is the one `f` holds.
            Value::Var(f) if !asked.contains(f) => {
                asked.push(v);
                let of = factory_of(data, cx, *f, in_reach, asked);
                asked.pop();
                of?
            }
            _ => return None,
        };
        if g.is_some_and(|had| had != d) || !in_reach(data, d) {
            return None;
        }
        g = Some(d);
    }
    g
}

/// `n`, an argument, with each closure a factory made copied: `n` itself, in the arms of a branch,
/// and what a call may hand back or keep.
fn copied(
    data: &mut Data,
    cx: &Caller,
    n: &Value,
    like: &Attribute,
    in_reach: &dyn Fn(&Data, u32) -> bool,
    made: &mut Vec<u32>,
) -> Value {
    match n {
        Value::Span(s) => {
            let inner = copied(data, cx, &s.1, like, in_reach, made);
            Value::Span(Box::new((s.0, inner)))
        }
        Value::Var(v) => factory_of(data, cx, *v, in_reach, &mut vec![*v])
            .and_then(|g| copier(data, g, like, made))
            .map_or_else(|| n.clone(), |c| Value::Call(c, vec![n.clone()])),
        Value::If(cond, t, e) => Value::If(
            cond.clone(),
            Box::new(copied(data, cx, t, like, in_reach, made)),
            Box::new(copied(data, cx, e, like, in_reach, made)),
        ),
        Value::Block(b) if b.name != "fn_ref_with_closure" => {
            let mut b = b.clone();
            if let Some(l) = b.operators.last_mut() {
                *l = copied(data, cx, l, like, in_reach, made);
            }
            Value::Block(b)
        }
        Value::Call(g, args) if is_fn(data.def(*g).returned()) => {
            copied_call(data, cx, *g, args, in_reach, made)
        }
        _ => n.clone(),
    }
}

/// The call of `g` with each closure in `args` copied.
pub(crate) fn copied_call(
    data: &mut Data,
    cx: &Caller,
    g: u32,
    args: &[Value],
    in_reach: &dyn Fn(&Data, u32) -> bool,
    made: &mut Vec<u32>,
) -> Value {
    let own = is_copier(data, g);
    let mut out = Vec::with_capacity(args.len());
    for (i, a) in args.iter().enumerate() {
        let like = data.def(g).attributes().get(i).cloned();
        out.push(match like {
            Some(like) if !own && is_fn(&like.typedef) => {
                copied(data, cx, a, &like, in_reach, made)
            }
            _ => a.clone(),
        });
    }
    Value::Call(g, out)
}

/// The one function that made every closure local `v` of `caller` holds.
fn maker(data: &Data, caller: u32, v: u16) -> Option<u32> {
    let def = data.def(caller);
    let def_body = data.body(caller);
    let cx = Caller {
        nr: caller,
        vars: &def_body.variables,
        body: &def_body.code,
    };
    let reach = |d: &Data, g: u32| crate::variants::in_reach(d, caller, g);
    factory_of(data, &cx, v, &reach, &mut vec![v])
}

/// May releasing the closure local `v` of `caller` holds run a `drop`?  Read off the closures its
/// maker answers, or off every closure of the program where one is not known or holds another.
pub(crate) fn release_runs_a_drop(data: &Data, caller: u32, v: u16) -> bool {
    let runs = |record: u32| record != u32::MAX && crate::scopes::closure_runs_hooks(data, record);
    let holds_another = |record: u32| {
        record != u32::MAX
            && data
                .def(record)
                .attributes()
                .iter()
                .any(|a| is_fn(&a.typedef))
    };
    if !data.any_drop_hook() {
        return false;
    }
    match maker(data, caller, v).map(|g| answered_records(data, g)) {
        Some(records) if !records.is_empty() && !records.iter().any(|&r| holds_another(r)) => {
            records.into_iter().any(runs)
        }
        _ => (0..data.definitions()).any(|d| runs(data.def(d).closure_record())),
    }
}

/// Could a copy be made of the closure local `v` of `caller` holds?
pub(crate) fn can_copy_local(data: &Data, caller: u32, v: u16) -> bool {
    !off() && maker(data, caller, v).is_some()
}

/// The function that copies the closure local `v` of `caller` holds.
pub(crate) fn copier_of(data: &mut Data, caller: u32, v: u16, made: &mut Vec<u32>) -> Option<u32> {
    if off() {
        return None;
    }
    let g = maker(data, caller, v)?;
    // The function the copy goes to takes a closure: a parameter like that one.
    let mut like = (0..data.definitions())
        .flat_map(|d| data.def(d).attributes())
        .find(|a| !a.hidden && is_fn(&a.typedef))?
        .clone();
    like.typedef = data.body(caller).variables.tp(v).without_deps();
    copier(data, g, &like, made)
}
