// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-O-Owner`, `@FR-H-DropOnce`, `@FR-L-CapOwn` (loft#2983) — a vector whose elements run a drop
//! hook is captured with ONE producer behind it.
//!
//! A closure's record takes over the store the local names where the closure is built
//! (`@FR-L-CapHeap`), and releases it.  A local bound twice before that, or by a branch, was filled
//! by several producers, and which one the record took is a fact of the run: the elements a rebind
//! displaced ran no hook, and a producer whose elements the record took ran them again.
//!
//! So the local's life is cut at the closure.  What is bound ahead of it is another local, which no
//! closure captures and every release already answers for, and it moves into the captured local
//! behind the last of those binds:
//!
//! `q = f(1); q = f(2); c = fn() { len(q) }` is `p = f(1); p = f(2); q = p; c = fn() { len(q) }`.
//!
//! A rebind behind the closure leaves the closure's store alone (`@FR-L-CapHeap`): from there on the
//! name is another local again.
//!
//! A closure built in a block the vector outlives, and only called there, never owns (loft#2994):
//! `if … { q = f(2); c = fn() { len(q) }; c() } len(q)` captures a view, and the vector is a local
//! no closure captures.
//!
//! Closures like that ahead of one that leaves (loft#3079) are no place to cut: the vector's life is
//! cut at the first that leaves, and they capture views of the local it had until then.

use super::closure_keep::OnlyCalled;
use super::loop_names::{mentioned, rename_all};
use crate::data::{Data, Deps, Type, Value, v_block};
use crate::variables::Function;

/// Cut each captured droppable vector's life at its closures, in the bodies `fresh` names.
pub(super) fn bind_apart(data: &mut Data, fresh: &[u32]) {
    if !crate::keys::capture_binds() {
        return;
    }
    for &d in fresh {
        let vars = &data.body(d).variables;
        let asked: Vec<u16> = (0..vars.count())
            .filter(|&v| {
                vars.is_captured(v)
                    && matches!(vars.tp(v).base(), Type::Vector(_, _))
                    && !vars.is_argument(v)
                    && !vars.is_compiler_generated(v)
                    && data.type_owns_droppable_anywhere(vars.tp(v))
            })
            .collect();
        if asked.is_empty() {
            continue;
        }
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        let mut vars = data.bodies[d as usize].variables.clone();
        // A rebind whose value ends in the local itself is no start of another life: what its block
        // binds and hands up is the local behind the cut (`v = { v = mk(2); v }`).
        super::own_tail::as_statements(&mut code, &vars, data);
        let mut minted = Vec::new();
        for q in asked {
            at_home(&mut code, q, &mut vars, data, &mut minted);
        }
        if let Value::Block(bl) = code.unspan_mut() {
            for &w in minted.iter().rev() {
                bl.operators.insert(0, Value::Set(w, Box::new(Value::Null)));
            }
        }
        data.bodies[d as usize].variables = vars;
        data.bodies[d as usize].code = code;
    }
}

/// Cut `q`'s life in the innermost statement list every mention of `q` is in: an arm's, where one
/// arm alone names it.  `false`, and nothing changed, where `n` holds no such list.
fn at_home(n: &mut Value, q: u16, vars: &mut Function, data: &Data, minted: &mut Vec<u16>) -> bool {
    if !has_list(n, q) {
        return false;
    }
    match n.unspan_mut() {
        Value::Block(bl) | Value::Loop(bl) => {
            list_at_home(&mut bl.operators, q, vars, data, minted);
        }
        Value::Insert(ops) => list_at_home(ops, q, vars, data, minted),
        Value::If(_, t, f) => {
            let arm = if names(t, q) { t } else { f };
            at_home(arm, q, vars, data, minted);
        }
        _ => {}
    }
    true
}

fn list_at_home(
    ops: &mut Vec<Value>,
    q: u16,
    vars: &mut Function,
    data: &Data,
    minted: &mut Vec<u16>,
) {
    let naming: Vec<usize> = (0..ops.len()).filter(|&i| names(&ops[i], q)).collect();
    if let [only] = naming[..]
        && at_home(&mut ops[only], q, vars, data, minted)
    {
        return;
    }
    cut(ops, q, vars, data, minted);
}

/// Is a statement list of `n` the one place that names `q`: its own, or one arm's alone?
fn has_list(n: &Value, q: u16) -> bool {
    match n.unspan() {
        Value::Block(_) | Value::Loop(_) | Value::Insert(_) => names(n, q),
        Value::If(test, t, f) => {
            !names(test, q) && names(t, q) != names(f, q) && (has_list(t, q) || has_list(f, q))
        }
        _ => false,
    }
}

/// Cut `q`'s life in `ops` at the first closure that captures it, and what a rebind behind that
/// closure starts likewise.
fn cut(ops: &mut Vec<Value>, q: u16, vars: &mut Function, data: &Data, minted: &mut Vec<u16>) {
    let Some(k) = ops.iter().position(|op| captures(op, q, data)) else {
        return;
    };
    let only = OnlyCalled::new(data, vars);
    let leaves =
        (k..ops.len()).find(|&i| captures(&ops[i], q, data) && !stays_at(ops, i, q, data, &only));
    // A bind while only closures that stay were built: the vector is lent to each of them.
    if ops[k..leaves.unwrap_or(ops.len())]
        .iter()
        .any(|op| binds_in(op, q))
    {
        if let Some(l) = leaves {
            if binds_in(&ops[l], q) || !lent_until(ops, l, q, vars, data, minted) {
                return;
            }
            return cut(ops, q, vars, data, minted);
        }
        // Named by one statement alone, the vector does not outlive it.
        let outlives = ops.iter().filter(|op| names(op, q)).count() > 1;
        if outlives {
            viewed(ops, q, vars, data);
        }
        return;
    }
    if binds_in(&ops[k], q) {
        return;
    }
    let mut k = k;
    // The move stands behind the last bind: a view taken from there on names the captured local's.
    if !bound_once(&ops[..k], q)
        && let Some(at) = behind_last_bind(&ops[..k], q, vars, data)
        && !viewed_across(ops, at, q, vars)
        && let Some((taken, w, _)) = moved_into(&mut ops[..at], q, vars, data)
    {
        minted.push(w);
        ops.insert(at, taken);
        k += 1;
        vars.depend(q, w);
    }
    if let Some(j) = (k + 1..ops.len()).find(|&j| binds_in(&ops[j], q))
        && !rebinds(&ops[j], q)
        && !crate::env_once!(std::env::var_os("LOFT_NO_PATH_REBIND_OWNER").is_some())
    {
        owned_from(ops, j, q, vars, data);
        return;
    }
    let Some(j) = (k + 1..ops.len()).find(|&j| rebinds(&ops[j], q)) else {
        return;
    };
    if ops[k..j].iter().skip(1).any(|op| binds_in(op, q)) || viewed_across(ops, j, q, vars) {
        return;
    }
    let mut rest = ops.split_off(j);
    let r = apart(&mut rest, q, vars, data);
    if let Some(b) = last_producer(ops, q, vars, data) {
        vars.depend(q, b);
    }
    cut(&mut rest, r, vars, data, minted);
    ops.append(&mut rest);
    // One name, one place in the order the scope releases its locals in: where it was declared.
    if let Some(first) = ops.iter().position(|op| names(op, q)) {
        ops.insert(first, Value::Set(r, Box::new(Value::Null)));
    }
}

/// Statement `j` is the first behind the closure that gives `q` another value, and does so on some
/// paths only: in an arm, or in a loop.  Where it does not, the name still has the store the
/// closure's record owns, so the name owns nothing from there on.  What a rebind makes is a local
/// `o`'s, and the name views it: `if c { q = f(2) }` is `r = q; if c { o = f(2); r = o }`.
fn owned_from(ops: &mut Vec<Value>, j: usize, q: u16, vars: &mut Function, data: &Data) {
    if viewed_across(ops, j, q, vars) {
        return;
    }
    let only = OnlyCalled::new(data, vars);
    let later = ops[j..].iter().any(|op| captures(op, q, data));
    if later && !stays(&ops[j..], q, data, &only) {
        return;
    }
    let mut rest = ops.split_off(j);
    let r = apart(&mut rest, q, vars, data);
    if later {
        let tp = vars.tp(r).clone();
        let lent = vars.add_temp_var(&format!("{LENT}{}", vars.count()), &tp);
        vars.set_captured(lent);
        lend(&mut rest, r, lent, vars, data);
    }
    let o = vars.copy_variable(r);
    vars.clear_captured(o);
    owner_binds_list(&mut rest, r, o, vars, data);
    // On some path the closure's record owns what the name views: to copy it on stays refused.
    vars.set_captured(r);
    let tp = vars.tp(r).with_deps(&Deps::frame(vec![q, o]));
    vars.set_type(r, tp);
    if let Some(b) = last_producer(ops, q, vars, data) {
        vars.depend(q, b);
    }
    ops.push(Value::Set(r, Box::new(Value::Var(q))));
    ops.append(&mut rest);
    if let Some(first) = ops.iter().position(|op| names(op, q)) {
        ops.insert(first, Value::Set(o, Box::new(Value::Null)));
    }
}

/// Each bind of the name `r` in `n` fills its owner `o`, and `r` views it from there on.  A literal is
/// filled by the statements behind its bind, which are the owner's too.
fn owner_binds(n: &mut Value, r: u16, o: u16, vars: &Function, data: &Data) {
    let n = n.unspan_mut();
    if let Value::Set(v, value) = n
        && *v == r
    {
        owner_binds(value, r, o, vars, data);
        *v = o;
        let bind = std::mem::replace(n, Value::Null);
        let named = Value::Set(r, Box::new(Value::Var(o)));
        *n = v_block(vec![bind, named], Type::Void, "owned bind");
        return;
    }
    if let Value::Block(bl) | Value::Loop(bl) = n {
        owner_binds_list(&mut bl.operators, r, o, vars, data);
    } else if let Value::Insert(ops) = n {
        owner_binds_list(ops, r, o, vars, data);
    } else {
        n.for_each_child_mut(&mut |c| owner_binds(c, r, o, vars, data));
    }
}

fn owner_binds_list(ops: &mut Vec<Value>, r: u16, o: u16, vars: &Function, data: &Data) {
    let mut i = 0;
    while i < ops.len() {
        if let Value::Set(v, value) = ops[i].unspan_mut()
            && *v == r
        {
            owner_binds(value, r, o, vars, data);
            *v = o;
            let end = i + behind_last_bind(&ops[i..], o, vars, data).unwrap_or(1);
            for op in &mut ops[i + 1..end] {
                rename_all(op, r, o);
            }
            ops.insert(end, Value::Set(r, Box::new(Value::Var(o))));
            i = end + 1;
        } else {
            owner_binds(&mut ops[i], r, o, vars, data);
            i += 1;
        }
    }
}

/// Up to its last bind ahead of statement `leaves`, where a closure that outlives the list is built,
/// `q` is a local no closure captures, lent to those built there; behind that bind its elements move
/// into `q`.  `false`, and nothing changed, where they cannot.
fn lent_until(
    ops: &mut Vec<Value>,
    leaves: usize,
    q: u16,
    vars: &mut Function,
    data: &Data,
    minted: &mut Vec<u16>,
) -> bool {
    let Some(at) = behind_last_bind(&ops[..leaves], q, vars, data) else {
        return false;
    };
    if viewed_across(ops, at, q, vars) {
        return false;
    }
    let Some((taken, w, p)) = moved_into(&mut ops[..at], q, vars, data) else {
        return false;
    };
    // A name of its own: the record that leaves finds its capture by the name `q` has.
    let tp = vars.tp(q).clone();
    let lent = vars.add_temp_var(&format!("{LENT}{}", vars.count()), &tp);
    vars.set_captured(lent);
    lend(&mut ops[..at], p, lent, vars, data);
    minted.push(w);
    ops.insert(at, taken);
    vars.depend(q, w);
    true
}

/// Does every closure over `q` in `ops` end no later than the statement list it is built in, with
/// no bind of `q` while it lives?  It is held by a local of that list which is only called, or
/// written as an argument of a function that only calls it.
fn stays(ops: &[Value], q: u16, data: &Data, only: &OnlyCalled) -> bool {
    (0..ops.len()).all(|k| stays_at(ops, k, q, data, only))
}

/// [`stays`] of the closures in statement `k` of `ops`.
fn stays_at(ops: &[Value], k: usize, q: u16, data: &Data, only: &OnlyCalled) -> bool {
    // A record built in the slot of another value lives as long as that value.  A holder a deeper
    // list gives the closure to, and this one names, outlives that list: a pass of a loop ends the
    // vector ahead of it, and past any other list the closure is held as if it were built here.
    if captures(&ops[k], q, data)
        && (built_in_place(&ops[k], data)
            || holders_within(&ops[k], q, data)
                .into_iter()
                .any(|(held, looped)| {
                    ops.iter()
                        .enumerate()
                        .any(|(i, op)| i != k && names(op, held) && !declares(op, held))
                        && (looped
                            || !ops[k + 1..]
                                .iter()
                                .all(|o| !binds_in(o, q) && only.local(data, o, held)))
                }))
    {
        return false;
    }
    match ops[k].unspan() {
        Value::Set(held, value) if is_closure(value) && captures(value, q, data) => ops[k + 1..]
            .iter()
            .all(|o| !binds_in(o, q) && only.local(data, o, *held)),
        // A generator local of this list, only stepped in it (`map`), ends with the list.
        Value::Set(held, value) if let Some((d, args)) = generator_over(value, q, data) => {
            closures_only_called(d, args, q, data, only)
                && ops[k + 1..]
                    .iter()
                    .all(|o| !binds_in(o, q) && only_stepped(o, *held, data))
        }
        _ => placed(&ops[k], q, data, only),
    }
}

/// The call `value` makes where it answers a generator that takes a closure over `q`.
fn generator_over<'a>(value: &'a Value, q: u16, data: &Data) -> Option<(u32, &'a [Value])> {
    match value.unspan() {
        Value::Call(d, args)
            if matches!(data.def(*d).returned().base(), Type::Iterator(..))
                && args.iter().any(|a| is_closure(a) && captures(a, q, data)) =>
        {
            Some((*d, args))
        }
        _ => None,
    }
}

/// Is each closure over `q` in the arguments of a call to `d` only called by it, and `q` bound by
/// none of them?  Another argument may give `q` a value the call then finds in the closure's place.
fn closures_only_called(d: u32, args: &[Value], q: u16, data: &Data, only: &OnlyCalled) -> bool {
    args.iter().enumerate().all(|(i, a)| {
        if is_closure(a) && captures(a, q, data) {
            only.argument(data, d, i) && !args.iter().any(|other| binds_in(other, q))
        } else {
            placed(a, q, data, only)
        }
    })
}

/// Is generator local `held` named in `n` only where it is stepped?
fn only_stepped(n: &Value, held: u16, data: &Data) -> bool {
    match n.unspan() {
        Value::Var(v) => *v != held,
        Value::Set(v, _) if *v == held => false,
        Value::Call(d, args)
            if [
                data.def_nr("OpCoroutineNext"),
                data.def_nr("OpCoroutineExhausted"),
            ]
            .contains(d) =>
        {
            args.iter().skip(1).all(|a| only_stepped(a, held, data))
        }
        other => {
            let mut all = true;
            other.for_each_child(&mut |c| all &= only_stepped(c, held, data));
            all
        }
    }
}

/// [`stays`] of the closures anywhere in `n`, a statement or a value.
fn placed(n: &Value, q: u16, data: &Data, only: &OnlyCalled) -> bool {
    if !captures(n, q, data) {
        return true;
    }
    match n.unspan() {
        // A value of `q` its own closure reads: the vector is displaced while the closure lives.
        Value::Set(v, _) if *v == q => false,
        _ if is_closure(n) => false,
        Value::Block(bl) | Value::Loop(bl) => stays(&bl.operators, q, data, only),
        Value::Insert(ops) => stays(ops, q, data, only),
        // A generator calls it at each step, after the statement.
        Value::Call(..) if generator_over(n, q, data).is_some() => false,
        Value::Call(d, args) => closures_only_called(*d, args, q, data, only),
        Value::Return(_) | Value::Yield(_) => false,
        other => {
            let mut all = true;
            other.for_each_child(&mut |c| all &= placed(c, q, data, only));
            all
        }
    }
}

/// The locals a list inside statement `n` binds to a closure over `q`, each with whether nothing may
/// name it past that list: a loop in `n` binds it, or it is a generator that takes the closure.
fn holders_within(n: &Value, q: u16, data: &Data) -> Vec<(u16, bool)> {
    fn below(n: &Value, q: u16, looped: bool, data: &Data, out: &mut Vec<(u16, bool)>) {
        let n = n.unspan();
        let looped = looped || matches!(n, Value::Loop(_));
        n.for_each_child(&mut |c| {
            if let Value::Set(held, value) = c.unspan()
                && captures(value, q, data)
            {
                let stepped = generator_over(value, q, data).is_some();
                if stepped || is_closure(value) {
                    out.push((*held, looped || stepped));
                }
            }
            below(c, q, looped, data, out);
        });
    }
    let mut out = Vec::new();
    below(n, q, false, data, &mut out);
    out
}

/// Is `op` the `null` that declares `x`?
fn declares(op: &Value, x: u16) -> bool {
    matches!(op.unspan(), Value::Set(v, value) if *v == x && matches!(value.unspan(), Value::Null))
}

/// Does `n` build a closure's record in the slot of another value (`h = H { f: fn() { … } }`)?
fn built_in_place(n: &Value, data: &Data) -> bool {
    let child = data.def_nr("OpChildRec");
    let mut hit = false;
    n.walk(&mut |c| {
        hit |= matches!(c.unspan(), Value::Set(_, value)
            if matches!(value.unspan(), Value::Call(d, _) if *d == child));
    });
    hit
}

fn is_closure(n: &Value) -> bool {
    matches!(n.unspan(), Value::Block(bl) if bl.name == "fn_ref_with_closure")
}

/// The closure records that capture a view [`lend`] made: they end no later than the vector, so
/// they borrow, and the frame's own release stands.
pub(super) fn lending_records(data: &Data, function: &Function, code: &Value) -> Vec<u32> {
    // Read off the builds: the vector, its view and the local a closure that leaves took the
    // elements to all have one name.
    let into = data.def_nr("OpSetDbRef");
    let mut out = Vec::new();
    code.walk(&mut |n| {
        if let Value::Call(d, args) = n.unspan()
            && *d == into
            && let [w, _, q, ..] = args.as_slice()
            && let (Value::Var(w), Value::Var(q)) = (w.unspan(), q.unspan())
            && is_lent(function, *q)
            && super::capture_builds::is_record_local(function, *w)
            && let Type::Reference(record, _) = function.tp(*w).base()
            && data.def(*record).label().starts_with("__closure_")
        {
            out.push(*record);
        }
    });
    out
}

/// Is `q`, which a record captures, a view [`lend`] made: does it depend on nothing but the vector's
/// own local, which no closure captures and which has the same name, or lent it under [`LENT`]?
/// The scan gives a view a variable per scope, so its own `captured` mark is not asked.
fn is_lent(function: &Function, q: u16) -> bool {
    let named = function.label(q).starts_with(LENT);
    matches!(function.tp(q).depend()[..], [p] if p != q
        && (named || !function.is_captured(p) && function.name(p) == function.name(q)))
}

/// What the views of [`lent_until`] are called.
const LENT: &str = "__lent_";

/// Give the vector a local of its own in `ops`, which no closure captures, and make `q` a view of
/// it taken where each closure is built.  Answers the vector's local.
fn viewed(ops: &mut [Value], q: u16, vars: &mut Function, data: &Data) -> u16 {
    let p = apart(ops, q, vars, data);
    lend(ops, p, q, vars, data);
    p
}

/// No closure captures `p` in `ops`: each takes `q`, a view of it, where it is built.
fn lend(ops: &mut [Value], p: u16, q: u16, vars: &mut Function, data: &Data) {
    vars.clear_captured(p);
    let tp = vars.tp(q).with_deps(&Deps::frame1(p));
    vars.set_type(q, tp);
    let into = data.def_nr("OpSetDbRef");
    for op in ops {
        views_at(op, p, q, into);
    }
}

/// Each closure's record in `n` takes the view `q` of `p`, bound just ahead of it.
fn views_at(n: &mut Value, p: u16, q: u16, into: u32) {
    let n = n.unspan_mut();
    if let Value::Call(d, args) = n
        && *d == into
        && let Some(taken) = args.get_mut(2)
        && matches!(taken.unspan(), Value::Var(v) if *v == p)
    {
        *taken = Value::Var(q);
        let build = std::mem::replace(n, Value::Null);
        *n = Value::Insert(vec![Value::Set(q, Box::new(Value::Var(p))), build]);
        return;
    }
    n.for_each_child_mut(&mut |c| views_at(c, p, q, into));
}

/// Is `q` bound by one plain statement of `ops`, so that one producer stands behind it?  The
/// `null` that declares it is no bind.
fn bound_once(ops: &[Value], q: u16) -> bool {
    let mut binds = 0;
    let mut plain = 0;
    for op in ops {
        op.walk(&mut |n| {
            if let Value::Set(v, value) = n.unspan()
                && *v == q
                && (binds > 0 || !matches!(value.unspan(), Value::Null))
            {
                binds += 1;
            }
        });
        plain += usize::from(plain_bind(op, q));
    }
    binds <= 1 && plain == binds
}

/// Does `op`, a statement of its own or one of an inserted group, bind `q` to one value?
fn plain_bind(op: &Value, q: u16) -> bool {
    match op.unspan() {
        Value::Set(v, value) => {
            *v == q
                && !matches!(value.unspan(), Value::Null)
                && !super::witness::is_value_branch(value)
        }
        Value::Insert(ops) => ops.iter().any(|o| plain_bind(o, q)),
        _ => false,
    }
}

/// Where the statement of the last bind of `q` in `ops` ends.  A literal is written as several
/// operations, the bind ahead of its elements, up to the next statement's line, and behind that
/// line, too: the scan closes a rebuilt literal there, and gives its backing back.
fn behind_last_bind(ops: &[Value], q: u16, vars: &Function, data: &Data) -> Option<usize> {
    let last = ops.iter().rposition(|op| binds_in(op, q))?;
    let literal = matches!(ops[last].unspan(), Value::Set(_, value)
        if super::backings::literal_backing_of(value, vars, data).is_some());
    if !literal {
        return Some(last + 1);
    }
    let next = (last + 1..ops.len()).find(|&i| matches!(ops[i].unspan(), Value::Line(_)));
    Some(next.map_or(ops.len(), |i| i + 1))
}

/// Does `op` start a new value of `q`: a bind, or a group whose first mention of `q` is one?
fn rebinds(op: &Value, q: u16) -> bool {
    match op.unspan() {
        Value::Set(v, _) => *v == q,
        Value::Insert(ops) => ops.iter().find(|o| names(o, q)).is_some_and(
            |o| matches!(o.unspan(), Value::Set(v, value) if *v == q && !names(value, q)),
        ),
        _ => false,
    }
}

fn names(n: &Value, x: u16) -> bool {
    let mut hit = false;
    n.walk(&mut |c| hit |= mentioned(c.unspan()) == Some(x));
    hit
}

fn binds_in(n: &Value, q: u16) -> bool {
    let mut hit = false;
    n.walk(&mut |c| hit |= matches!(c.unspan(), Value::Set(v, _) if *v == q));
    hit
}

/// Is a closure whose record takes `q`'s store built in `n`?
fn captures(n: &Value, q: u16, data: &Data) -> bool {
    let into = data.def_nr("OpSetDbRef");
    let mut hit = false;
    n.walk(&mut |c| {
        hit |= matches!(c.unspan(), Value::Call(d, args)
            if *d == into && matches!(args.get(2).map(Value::unspan), Some(Value::Var(v)) if *v == q));
    });
    hit
}

/// Does a variable that views `q` stand on both sides of `at`?  It would name the elements of one
/// part of the life and be read as the other's.
fn viewed_across(ops: &[Value], at: usize, q: u16, vars: &Function) -> bool {
    (0..vars.count()).any(|x| {
        x != q
            && vars.tp(x).depend().contains(&q)
            && ops[..at].iter().any(|op| names(op, x))
            && ops[at..].iter().any(|op| names(op, x))
    })
}

/// The store the last bind of `q` in `ops` fills.
fn last_producer(ops: &[Value], q: u16, vars: &Function, data: &Data) -> Option<u16> {
    let mut last = None;
    for op in ops {
        op.walk(&mut |n| {
            if let Value::Set(v, value) = n.unspan()
                && *v == q
            {
                last = super::backings::bind_backing_of(value, vars, data).or(last);
            }
        });
    }
    last
}

/// Give what `ops` says of `q` to a local of its own, with the producers bound there and what
/// views it there; `q` keeps the others.  Answers the local.
fn apart(ops: &mut [Value], q: u16, vars: &mut Function, data: &Data) -> u16 {
    let p = vars.copy_variable(q);
    if ops.iter().any(|op| captures(op, q, data)) {
        vars.set_captured(p);
    } else {
        vars.clear_captured(p);
    }
    // (A list an arm leaves as it was names itself there: that is no store of its own.)
    let mut deps = vars.tp(q).depend();
    deps.retain(|&d| d != q);
    let (here, there): (Vec<u16>, Vec<u16>) = deps
        .iter()
        .partition(|&&d| ops.iter().any(|op| names(op, d)));
    let tp = vars.tp(q).with_deps(&Deps::frame(here));
    vars.set_type(p, tp);
    let tp = vars.tp(q).with_deps(&Deps::frame(there));
    vars.set_type(q, tp);
    // The parser's type names the producer of the last bind alone.
    if let Some(b) = last_producer(ops, q, vars, data) {
        vars.depend(p, b);
    }
    for x in 0..vars.count() {
        if x != q && x != p && ops.iter().any(|op| names(op, x)) {
            let mut deps = vars.tp(x).depend();
            if deps.contains(&q) {
                deps.iter_mut().filter(|d| **d == q).for_each(|d| *d = p);
                let tp = vars.tp(x).with_deps(&Deps::frame(deps));
                vars.set_type(x, tp);
            }
        }
    }
    let mut rest = ops;
    // The value the part starts with may still read what the closure shares.
    if let Some((first, more)) = std::mem::take(&mut rest).split_first_mut() {
        match first.unspan_mut() {
            Value::Set(v, _) if *v == q => *v = p,
            other => rename_all(other, q, p),
        }
        rest = more;
    }
    for op in rest {
        rename_all(op, q, p);
    }
    p
}

/// Takes `head`'s part of `q`'s life [`apart`] to a local `p`, and answers the statement that
/// builds `q` a store of its own and moves `p`'s elements in, as `q = p` is written, with the
/// backing it makes.  `None`, and nothing changed, where the program has no store type for the
/// vector.  The third answer is `p`.
fn moved_into(
    head: &mut [Value],
    q: u16,
    vars: &mut Function,
    data: &Data,
) -> Option<(Value, u16, u16)> {
    let nullable = matches!(vars.tp(q), Type::Optional(_));
    let Type::Vector(elem, _) = vars.tp(q).base().without_deps() else {
        return None;
    };
    let wrapper = data.def_nr(&data.vector_wrapper_name(&elem));
    let vec_def = data.collection_def_nr(&elem);
    let row = elem.heap_def_nr()?;
    let known = |d: u32| Value::Int(i32::from(data.def(d).known_type()));
    if [wrapper, vec_def].contains(&u32::MAX) {
        return None;
    }
    let call = |op: &str, args: Vec<Value>| Value::Call(data.def_nr(op), args);
    let w = vars.vector_backing(&Type::Reference(wrapper, Deps::none()));
    let p = apart(head, q, vars, data);
    let slot = call(
        "OpGetField",
        vec![Value::Var(w), Value::Int(0), known(vec_def)],
    );
    // A nullable vector's null is carried along.
    let copy = if nullable {
        "OpReplaceVector"
    } else {
        "OpAppendVector"
    };
    let ops = vec![
        call("OpDatabase", vec![Value::Var(w), known(wrapper)]),
        Value::Set(q, Box::new(slot)),
        call(
            "OpSetInt4",
            vec![Value::Var(w), Value::Int(0), Value::Int(0)],
        ),
        call(copy, vec![Value::Var(q), Value::Var(p), known(row)]),
    ];
    Some((Value::Insert(ops), w, p))
}
