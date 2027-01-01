// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#3441, `@FR-L-CapOwn` — a closure handed over through a function value: `a = w(f)` where
//! `a` outlives `f`.  A call by name reads what its callee's answer holds; a call through a value
//! cannot, so the call itself says whose `f` is from there on.
//!
//! A function taking and answering closures has two bodies, both known when it is compiled: its
//! own, which is lent what it is given, and its owning version (`<key>@mv<mask>`, `variants`),
//! which releases it or lets its answer hold it.  The call site picks one, by the text around it:
//! it hands `f` over where the answer may outlive `f` and nothing reads `f` afterwards, and lends
//! it everywhere else.  The value is the same in both, and nothing is asked when the program runs.
//! `LOFT_NO_VALUE_HAND_OVER=1` lends at every call.

use super::{LET_GO, SiteCx, is_fn_ref, owns_store};
use crate::data::{Data, Type, Value, v_block};
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// The block around an argument a call through a function value hands over.
pub(crate) const HANDED: &str = "handed_closure";

fn off() -> bool {
    crate::env_once!(crate::keys::env_set("LOFT_NO_VALUE_HAND_OVER"))
}

/// Is `a`, an argument of a call through a value, the callee's from the call on?
pub(crate) fn is_handed(a: &Value) -> bool {
    matches!(a.unspan(), Value::Block(b) if b.name == HANDED)
}

/// The local whose closure the argument `a` hands over.
pub(crate) fn handed_local(a: &Value) -> Option<u16> {
    match a.unspan() {
        Value::Block(b) if b.name == HANDED => match b.operators.last()?.unspan() {
            Value::Var(v) => Some(*v),
            _ => None,
        },
        _ => None,
    }
}

/// The locals whose closures the call `n` through a value hands over.
pub(crate) fn handed_locals(n: &Value) -> Vec<u16> {
    match called(n) {
        Some(Value::CallRef(_, args)) => args.iter().filter_map(handed_local).collect(),
        _ => Vec::new(),
    }
}

/// Does `rhs`, a call through a value, hand over local `v`?
pub(crate) fn hands(rhs: &Value, v: u16) -> bool {
    handed_locals(rhs).contains(&v)
}

/// The arguments a call through a value hands over, as a parameter mask.
pub(crate) fn handed_mask<'a>(args: impl Iterator<Item = &'a Value>) -> u64 {
    args.take(64)
        .enumerate()
        .filter(|(_, a)| is_handed(a))
        .fold(0, |mask, (i, _)| mask | (1 << i))
}

/// The closures a function of `params` takes, as a mask, where it answers one.
fn closures_taken<'a>(params: impl Iterator<Item = &'a Type>, answer: &Type) -> u64 {
    if !is_fn_ref(answer) {
        return 0;
    }
    params
        .take(64)
        .enumerate()
        .filter(|(_, tp)| is_fn_ref(tp))
        .fold(0, |mask, (i, _)| mask | (1 << i))
}

/// [`closures_taken`] of function `f`.
pub(crate) fn taken_by(data: &Data, f: u32) -> u64 {
    let def = data.def(f);
    let shown = def
        .attributes()
        .iter()
        .filter(|a| !a.hidden && a.name != "__closure");
    closures_taken(shown.map(|a| &a.typedef), def.returned())
}

/// Is `f` the owning version of a function, of closures it takes?  Its file declares it beside the
/// function: a call through a value, in any file, may hand those closures over.
pub(crate) fn is_owning_version(data: &Data, f: u32) -> bool {
    let def = data.def(f);
    let mask = def.moved_params();
    mask != 0 && def.name.matches('@').count() == 1 && mask & !taken_by(data, f) == 0
}

/// The closures any function read here can be handed, each way a call may hand them (every mask
/// within [`taken_by`]).  A per-file build makes those versions whether a call here asks for them
/// or not: the call may stand in another file.
pub(super) fn masks_taken(data: &Data) -> Vec<u64> {
    let mut out = Vec::new();
    for f in 0..data.definitions() {
        let def = data.def(f);
        if !matches!(def.def_type, crate::data::DefType::Function)
            || def.name.contains('@')
            || matches!(data.body(f).code, Value::Null)
        {
            continue;
        }
        let taken = taken_by(data, f);
        let mut mask = taken;
        while mask != 0 {
            if !out.contains(&mask) {
                out.push(mask);
            }
            mask = (mask - 1) & taken;
        }
    }
    out.sort_unstable();
    out
}

/// The closures a call of the function value `w` takes, as a mask, where it answers one.
pub(crate) fn taken_through(vars: &Function, w: u16) -> u64 {
    match vars.tp(w).base() {
        // A `&` parameter picks a body of its own (`Data::store_text_instance`).
        Type::Function(params, ..)
            if params.iter().any(|p| matches!(p.base(), Type::RefVar(_))) =>
        {
            0
        }
        Type::Function(params, answer, ..) => closures_taken(params.iter(), answer),
        _ => 0,
    }
}

fn context<'a>(data: &'a Data, caller: u32, kept: &'a crate::fxhash::FxHashSet<u16>) -> SiteCx<'a> {
    SiteCx {
        data,
        caller,
        function: &data.body(caller).variables,
        loop_kept: kept,
        mixed: std::cell::OnceCell::new(),
    }
}

/// What a statement hands over.
#[derive(Default)]
struct Hand {
    /// The locals it lets go of, where it is no exit.
    let_go: Vec<u16>,
    /// The locals it hands a copy of: each is read again.
    copied: Vec<u16>,
    /// The arguments it only lends, by their address.
    lent: Vec<usize>,
    /// Whether it hands over anything.
    any: bool,
}

/// What may become of a closure local at a call.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// The callee's: nothing reads it afterwards.
    Goes,
    /// Read again: a copy of it goes.
    Copied,
    /// It lives at least as long as the answer.
    Lent,
    /// None of these: the call stays as it is.
    Stays,
}

/// May the call `n` through a value hand over the closures it is given, `fate` telling of a local
/// what may become of it?  What it does goes to `hand`.
fn can_hand(cx: &SiteCx, n: &Value, fate: &dyn Fn(u16) -> Fate, hand: &mut Hand) -> bool {
    let Value::CallRef(w, args) = n.unspan() else {
        return false;
    };
    let taken = taken_through(cx.function, *w);
    taken != 0
        && args.iter().take(64).enumerate().all(|(i, a)| {
            if taken & (1 << i) == 0 {
                return true;
            }
            let goes = match a.unspan() {
                Value::Var(t) => match fate(*t) {
                    Fate::Goes if !hand.let_go.contains(t) && t != w => {
                        hand.let_go.push(*t);
                        true
                    }
                    Fate::Copied => {
                        hand.copied.push(*t);
                        true
                    }
                    Fate::Lent => {
                        hand.lent.push(std::ptr::from_ref(a.unspan()) as usize);
                        return true;
                    }
                    Fate::Goes | Fate::Stays => false,
                },
                // A function that captures nothing has no closure to hand.
                Value::Int(_) | Value::FnRef(_, u16::MAX, _) => {
                    hand.lent.push(std::ptr::from_ref(a.unspan()) as usize);
                    return true;
                }
                Value::CallRef(inner, _) if taken_through(cx.function, *inner) != 0 => {
                    can_hand(cx, a, fate, hand)
                }
                Value::Call(..) | Value::CallRef(..) => {
                    crate::scopes::released_here(a, cx.function, cx.data)
                        || super::moved_closures(cx.data, cx.caller, cx.function, a, &[], &[])
                            .is_some()
                }
                _ => false,
            };
            hand.any |= goes;
            goes
        })
}

/// Can local `t` be handed over: a closure local that is its closure's one name?
fn one_name(cx: &SiteCx, t: u16) -> bool {
    let vars = cx.function;
    is_fn_ref(vars.tp(t))
        && !vars.is_argument(t)
        && !vars.is_captured(t)
        && !vars.rebind_keeps_displaced(t)
        && !vars.is_skip_free(t)
        && (owns_store(vars, t, true)
            || vars
                .tp(t)
                .depend()
                .iter()
                .all(|&d| d == t || d & 0x8000 != 0 || vars.label(d).starts_with("___clos_"))
                && crate::scopes::leaves_with(cx.data, vars, cx.data.body(cx.caller).code(), t))
        && !(0..vars.count())
            .any(|w| w != t && is_fn_ref(vars.tp(w)) && vars.tp(w).depend().contains(&t))
        && !cx.mixes_ownership(t)
}

/// The call through a value that `n` answers: itself, or the last of the block that reads the
/// function out of a field or an element first.
pub(crate) fn called(n: &Value) -> Option<&Value> {
    match n.unspan() {
        Value::Block(b) if matches!(b.name, "fn_call_tmp" | "fnlink" | "captured_fn_ref_call") => {
            b.operators.last().and_then(called)
        }
        c @ Value::CallRef(..) => Some(c),
        _ => None,
    }
}

/// How often `n` names local `v`, a call through it counted apart: `(as a value, called)`.
fn mentions(n: &Value, v: u16) -> (usize, usize) {
    let (mut named, mut called) = (0, 0);
    n.walk(&mut |x| match x {
        Value::Var(y) | Value::FnRef(_, y, _) | Value::FnRefDnr(y) if *y == v => named += 1,
        Value::CallRef(y, _) if *y == v => called += 1,
        Value::Set(y, rhs) if *y == v && !matches!(rhs.unspan(), Value::Null) => called += 1,
        _ => {}
    });
    (named, called)
}

/// Does `v` end before `other` is last named?  The innermost block or pass of a loop that holds
/// every place `v` is named misses one of `other`.
fn ends_before(code: &Value, v: u16, other: u16) -> bool {
    fn all(n: &Value, v: u16) -> usize {
        let (named, called) = mentions(n, v);
        named + called
    }
    // How often the innermost block under `n` that names `v` `whole` times names `other`.
    fn home(n: &Value, (v, whole): (u16, usize), other: u16) -> Option<usize> {
        let mut found = None;
        n.for_each_child(&mut |c| {
            if found.is_none() {
                found = home(c, (v, whole), other);
            }
        });
        found.or_else(|| {
            (matches!(n, Value::Block(_) | Value::Loop(_)) && all(n, v) == whole)
                .then(|| all(n, other))
        })
    }
    home(code, (v, all(code, v)), other).is_some_and(|here| here < all(code, other))
}

/// Would the call `n` through a value, an exit of `f`, hand over the parameters `given`?
pub(super) fn hands_on(data: &Data, f: u32, n: &Value, given: &[u16]) -> bool {
    let kept = crate::fxhash::FxHashSet::default();
    let cx = context(data, f, &kept);
    let fate = |t: u16| {
        if given.contains(&t) {
            Fate::Goes
        } else if cx.function.is_argument(t) {
            Fate::Lent
        } else {
            Fate::Stays
        }
    };
    !off() && can_hand(&cx, n, &fate, &mut Hand::default())
}

/// The calls of `caller` that hand a closure over through a value, by their address; `copies` are
/// the locals a copy can be made of.
fn sites(cx: &SiteCx, copies: &dyn Fn(u16) -> bool) -> HashMap<usize, Hand> {
    fn visit(
        cx: &SiteCx,
        n: &Value,
        pass: Option<&Value>,
        copies: &dyn Fn(u16) -> bool,
        out: &mut HashMap<usize, Hand>,
    ) {
        if let Value::Set(u, rhs) = n
            && let Some(call) = called(rhs)
        {
            let code = cx.data.body(cx.caller).code();
            let beyond = |v: u16| {
                let (named, all) = mentions(code, v);
                pass.is_some_and(|pass| {
                    let (n, c) = mentions(pass, v);
                    n + c < named + all
                })
            };
            // The answer outlives the block or the pass that made what it holds, or leaves by a name.
            let named = mentions(code, *u).0 > 0;
            let fate = |t: u16| {
                // Which function the value is decides when a `drop` runs: in the call, or with the
                // answer.  Lent, it runs at the end of the closure's own block.
                if crate::closure_copy::release_runs_a_drop(cx.data, cx.caller, t) {
                    Fate::Stays
                } else if one_name(cx, t)
                    && crate::spent::read_after_move(cx.data, cx.caller, n, t) == Some(false)
                {
                    Fate::Goes
                } else if !named && !ends_before(code, t, *u) {
                    Fate::Lent
                } else if copies(t) {
                    Fate::Copied
                } else {
                    Fate::Stays
                }
            };
            let mut hand = Hand::default();
            if (named || beyond(*u)) && can_hand(cx, call, &fate, &mut hand) && hand.any {
                // `a = w(a)`: the answer takes the name's place.
                hand.let_go.retain(|t| t != u);
                out.insert(std::ptr::from_ref(call) as usize, hand);
            }
        }
        let pass = if matches!(n, Value::Loop(_) | Value::Block(_)) {
            Some(n)
        } else {
            pass
        };
        n.for_each_child(&mut |c| visit(cx, c, pass, copies, out));
    }
    let mut out = HashMap::default();
    let code = cx.data.body(cx.caller).code();
    visit(cx, code, None, copies, &mut out);
    if is_fn_ref(cx.data.def(cx.caller).returned()) {
        crate::scopes::any_exit(code, &mut |e| {
            let fate = |t: u16| {
                if cx.function.is_argument(t) {
                    Fate::Lent
                } else if one_name(cx, t) && mentions(e, t) == (1, 0) {
                    Fate::Goes
                } else {
                    Fate::Stays
                }
            };
            let mut hand = Hand::default();
            if can_hand(cx, e, &fate, &mut hand) && hand.any {
                hand.let_go.clear();
                out.insert(std::ptr::from_ref(e.unspan()) as usize, hand);
            }
            false
        });
    }
    out
}

/// Wrap each closure the call `n` hands over, and those a call in it does; the masks go to `masks`.
fn wrap(
    types: &[Option<(u64, Vec<Type>)>],
    n: &mut Value,
    hand: &Hand,
    copies: &HashMap<u16, u32>,
    masks: &mut Vec<u64>,
) {
    let Value::CallRef(w, args) = n.unspan_mut() else {
        return;
    };
    let Some((taken, params)) = &types[usize::from(*w)] else {
        return;
    };
    let mut mask = 0;
    for (i, a) in args.iter_mut().take(64).enumerate() {
        if taken & (1 << i) == 0
            || hand
                .lent
                .contains(&(std::ptr::from_ref(a.unspan()) as usize))
        {
            continue;
        }
        wrap(types, a, hand, copies, masks);
        let mut given = std::mem::replace(a, Value::Null);
        if let Value::Var(t) = given.unspan()
            && hand.copied.contains(t)
        {
            given = Value::Call(copies[t], vec![given]);
        }
        *a = v_block(vec![given], params[i].without_deps(), HANDED);
        mask |= 1 << i;
    }
    if mask != 0 && !masks.contains(&mask) {
        masks.push(mask);
    }
}

/// `a = if c { w(f) } else { made(1) }` as `if c { a = w(f); } else { a = made(1); }`: which arm
/// runs says whether `f` is handed over.
fn bind_in_arms(data: &mut Data, caller: u32) {
    fn takes_in_an_arm(cx: &SiteCx, n: &Value) -> bool {
        match n.unspan() {
            Value::If(_, t, e) => takes_in_an_arm(cx, t) || takes_in_an_arm(cx, e),
            Value::Block(b) if b.name != "fn_call_tmp" => {
                b.operators.last().is_some_and(|l| takes_in_an_arm(cx, l))
            }
            _ => {
                matches!(called(n), Some(Value::CallRef(w, _)) if taken_through(cx.function, *w) != 0)
            }
        }
    }
    // A `match` puts what it matches on ahead of its branches.
    fn branches(n: &Value) -> bool {
        match n.unspan() {
            Value::If(..) => true,
            Value::Block(b) => {
                !matches!(
                    b.name,
                    "fn_call_tmp" | "fnlink" | "captured_fn_ref_call" | "fn_ref_with_closure"
                ) && b.operators.last().is_some_and(branches)
            }
            _ => false,
        }
    }
    fn bind(n: &mut Value, u: u16) {
        match n.unspan_mut() {
            Value::If(_, t, e) => {
                bind(t, u);
                bind(e, u);
            }
            Value::Block(b)
                if !matches!(
                    b.name,
                    "fn_call_tmp" | "fnlink" | "captured_fn_ref_call" | "fn_ref_with_closure"
                ) && b.name != crate::closure_copy::FIELD_READ
                    && !b.operators.is_empty() =>
            {
                bind(b.operators.last_mut().expect("not empty"), u);
                b.result = Type::Void;
            }
            Value::Return(_) | Value::Break(_) | Value::Continue(_) => {}
            other => {
                let given = std::mem::replace(other, Value::Null);
                *other = Value::Set(u, Box::new(given));
            }
        }
    }
    fn apply(n: &mut Value, found: &HashMap<usize, bool>) {
        if let Value::Set(u, rhs) = n
            && let Some(&first) = found.get(&(std::ptr::from_ref(&**rhs) as usize))
        {
            let u = *u;
            let mut arms = std::mem::replace(&mut **rhs, Value::Null);
            bind(&mut arms, u);
            *n = if first {
                Value::Insert(vec![Value::Set(u, Box::new(Value::Null)), arms])
            } else {
                arms
            };
        }
        // Both statements stand in the list the bind stood in: `spent` reads that one by one.
        if let Value::Block(b) | Value::Loop(b) = n {
            let mut i = 0;
            while i < b.operators.len() {
                let bound = matches!(b.operators[i].unspan(), Value::Set(..));
                apply(&mut b.operators[i], found);
                if bound && let Value::Insert(two) = b.operators[i].unspan_mut() {
                    let two = std::mem::take(two);
                    let next = i + two.len();
                    b.operators.splice(i..=i, two);
                    i = next;
                } else {
                    i += 1;
                }
            }
            return;
        }
        n.for_each_child_mut(&mut |c| apply(c, found));
    }
    let kept = crate::fxhash::FxHashSet::default();
    let found = {
        let cx = context(data, caller, &kept);
        let mut found: HashMap<usize, bool> = HashMap::default();
        let mut bound = crate::fxhash::FxHashSet::default();
        data.body(caller).code.walk(&mut |n| {
            if let Value::Set(u, rhs) = n {
                if is_fn_ref(cx.function.tp(*u)) && branches(rhs) && takes_in_an_arm(&cx, rhs) {
                    found.insert(std::ptr::from_ref(&**rhs) as usize, !bound.contains(u));
                }
                bound.insert(*u);
            }
        });
        found
    };
    if !found.is_empty() {
        let mut code = std::mem::replace(&mut data.bodies[caller as usize].code, Value::Null);
        apply(&mut code, &found);
        data.bodies[caller as usize].code = code;
    }
}

/// Hand over what `caller`'s calls through a value may; each mask handed goes to `masks`.  Answers
/// the functions made for it, which copy a closure.
pub(super) fn hand_over(data: &mut Data, caller: u32, masks: &mut Vec<u64>) -> Vec<u32> {
    fn apply(n: &mut Value, found: &HashMap<usize, Hand>, wrap: &mut dyn FnMut(&mut Value, &Hand)) {
        let here = |n: &Value| found.get(&(std::ptr::from_ref(n) as usize));
        if matches!(n, Value::CallRef(..))
            && let Some(hand) = here(n)
        {
            wrap(n, hand);
            return;
        }
        let list = match n {
            Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
            Value::Insert(ops) => Some(ops),
            _ => None,
        };
        if let Some(list) = list {
            // Taken in place: a statement keeps its address until it is looked up.
            let mut later: Vec<(usize, Vec<u16>)> = Vec::new();
            for (i, op) in list.iter_mut().enumerate() {
                if let Value::Set(_, rhs) = op.unspan()
                    && let Some(hand) = called(rhs).and_then(here)
                {
                    later.push((i, hand.let_go.clone()));
                }
                apply(op, found, wrap);
            }
            for (i, gone) in later.into_iter().rev() {
                if !gone.is_empty() {
                    let sets = gone
                        .iter()
                        .map(|&t| Value::Set(t, Box::new(Value::Null)))
                        .collect();
                    list.insert(i + 1, v_block(sets, Type::Void, LET_GO));
                }
            }
            return;
        }
        n.for_each_child_mut(&mut |c| apply(c, found, wrap));
    }
    let mut made = Vec::new();
    if off()
        || !data
            .body(caller)
            .code
            .any_node(&mut |n| matches!(n, Value::CallRef(..)))
    {
        return made;
    }
    bind_in_arms(data, caller);
    let kept = crate::fxhash::FxHashSet::default();
    // A copy is made only of a local whose call could hand it over if there were one.
    let wanted: Vec<u16> = {
        let cx = context(data, caller, &kept);
        let mut wanted: Vec<u16> = sites(&cx, &|t| {
            crate::closure_copy::can_copy_local(data, caller, t)
        })
        .into_values()
        .flat_map(|h| h.copied)
        .collect();
        wanted.sort_unstable();
        wanted.dedup();
        wanted
    };
    let mut copies: HashMap<u16, u32> = HashMap::default();
    for t in wanted {
        if let Some(c) = crate::closure_copy::copier_of(data, caller, t, &mut made) {
            copies.insert(t, c);
        }
    }
    let (found, types) = {
        let cx = context(data, caller, &kept);
        let types: Vec<Option<(u64, Vec<Type>)>> = (0..cx.function.count())
            .map(
                |w| match (taken_through(cx.function, w), cx.function.tp(w).base()) {
                    (0, _) => None,
                    (mask, Type::Function(params, ..)) => Some((mask, params.clone())),
                    _ => None,
                },
            )
            .collect();
        (sites(&cx, &|t| copies.contains_key(&t)), types)
    };
    if found.is_empty() {
        return made;
    }
    let mut code = std::mem::replace(&mut data.bodies[caller as usize].code, Value::Null);
    apply(&mut code, &found, &mut |n, hand| {
        wrap(&types, n, hand, &copies, masks);
    });
    data.bodies[caller as usize].code = code;
    made
}

/// Build the owning version of each function of this compilation that takes and answers closures,
/// for the calls that hand one over.  One whose body cannot own what it takes is lent it at every
/// call.
pub(super) fn owning_versions(
    data: &mut Data,
    database: &crate::database::Stores,
    masks: &[u64],
    built: &mut HashMap<(u32, u64, bool), u32>,
) -> Vec<u32> {
    let report = crate::env_once!(std::env::var("LOFT_MOVED_VARIANT").is_ok_and(|v| v == "report"));
    let mut made = Vec::new();
    for f in 0..data.definitions() {
        if !matches!(data.def(f).def_type, crate::data::DefType::Function)
            || data.def(f).name.contains('@')
        {
            continue;
        }
        let taken = taken_by(data, f);
        for &mask in masks {
            if mask & !taken != 0 || built.contains_key(&(f, mask, false)) {
                continue;
            }
            let why = if super::owned_callee(data, f) {
                (0..64usize)
                    .filter(|&i| mask & (1 << i) != 0)
                    .try_for_each(|i| {
                        super::param_leaves_whole(data, f, i, mask, true, &[(f, mask)], true)
                    })
            } else {
                Err("no body of its own to copy")
            };
            if let Err(why) = why {
                if report {
                    eprintln!("owning version of {}: none, {why}", data.def(f).name);
                }
                continue;
            }
            let v = super::variant(data, database, f, mask);
            built.insert((f, mask, false), v);
            made.push(v);
        }
    }
    made
}
