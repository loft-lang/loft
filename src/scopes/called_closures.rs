// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-G-Call` — a closure a generator call reads lives as long as the handle.
//!
//! A generator's body runs after its call returned, and it reads the closure it was called
//! through and each closure it was handed.  The caller's name for that closure may end or be
//! bound again first.  Before the scan places any release, this step gives such a closure one
//! owner that lasts, decided by the text:
//!
//! - the handle stays a local beside the name: where the name is bound again while the handle
//!   lives, the displaced closure moves to a local of the handle's block (`__fwait_N`), and that
//!   block's end releases it;
//! - the handle leaves, or lies outside the name's block: the frame takes the closure
//!   (`OpCoroutineAdopt`), where nothing reads the name after the call.
//!
//! A handle that stays local over a name bound once needs neither, and its code is unchanged.
//! Nor is a call through a name that is read again while its handle leaves: the two then need a
//! closure each, which is the copy of @PLN239 P5 S8 (D-cor-6).

use super::closure_keep::{builds_given, dead_after_each, given_by};
use crate::data::{Data, Type, Value, v_block, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// The blocks around a node, outermost first: each block's address, and whether it is a loop.
type Path = Vec<(usize, bool)>;

/// A generator call reading a closure: through its callee or as its argument `arg`.
struct Site {
    node: usize,
    /// The statement that binds the handle, or the call itself.
    bind: usize,
    /// The closure waits already, bound beside the call.
    kept: bool,
    at: usize,
    path: Path,
    /// The local the call's handle is bound to directly.
    handle: Option<u16>,
    arg: Option<usize>,
    /// The fn local that holds the closure, or none for one written in place.
    holder: Option<u16>,
    /// The call's type, an `iterator<T>`.
    answer: Type,
}

/// `v = …` of a fn local, a value of its own.
struct Bind {
    node: usize,
    at: usize,
    path: Path,
    waits: bool,
}

#[derive(Default)]
struct Found {
    at: usize,
    /// Within a call whose closure waits beside it.
    kept: bool,
    sites: Vec<Site>,
    binds: HashMap<u16, Vec<Bind>>,
    /// The block each local is first bound in.
    home: HashMap<u16, Path>,
    /// The handles something other than a step reads.
    leaves: HashSet<u16>,
}

fn addr(n: &Value) -> usize {
    std::ptr::from_ref(n.unspan()) as usize
}

/// Place the owner of every closure a generator frame of this body reads.
pub(super) fn closures_outlive_their_frames(code: &mut Value, vars: &mut Function, data: &Data) {
    let adopt = data.def_nr("OpCoroutineAdopt");
    if adopt == u32::MAX
        || off()
        || !(0..vars.count()).any(|v| matches!(vars.tp(v).base(), Type::Iterator(..)))
            && !code.any_node(&mut |n| generator_call(n, vars, data))
    {
        return;
    }
    let mut waits: HashSet<u16> = HashSet::default();
    // One edit per round: an edit moves the nodes the next one is found by.
    while edit_one(code, vars, data, adopt, &mut waits) {}
}

/// `LOFT_NO_CLOSURE_OUTLIVES=1` leaves each closure with the name it was called through.
pub(super) fn off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_CLOSURE_OUTLIVES").is_some())
}

/// Is `v` a closure's waiting local (`__fwait_N`)?
pub(super) fn waits(vars: &Function, v: u16) -> bool {
    vars.label(v).starts_with("__fwait_")
}

fn edit_one(
    code: &mut Value,
    vars: &mut Function,
    data: &Data,
    adopt: u32,
    waits: &mut HashSet<u16>,
) -> bool {
    let mut found = Found::default();
    let mut path = Path::new();
    found.walk(code, vars, data, adopt, waits, &mut path);
    // The handle that lives longest first: what waits for it waits for the others too.
    found.sites.sort_by_key(|s| (s.path.len(), s.at));
    for s in &found.sites {
        let name = vars.count();
        let Some(v) = s.holder else {
            // A closure written in place ends with the caller's block.
            let mut given = false;
            code.walk(&mut |n| {
                if addr(n) == s.node
                    && let (Value::Call(_, args) | Value::CallRef(_, args), Some(i)) =
                        (n.unspan(), s.arg)
                {
                    given = given_by(&args[i], data, vars, code).is_some();
                }
            });
            if found.stays(s, None) || !given {
                continue;
            }
            let tp = operand_type(code, s, vars, data);
            let own = vars.add_temp_var(&format!("__fown_{name}"), &tp);
            return own_name(code, s, own, adopt);
        };
        if found.stays(s, Some(v)) {
            let Some(live) = s.handle.and_then(|h| found.home.get(&h)) else {
                continue;
            };
            let binds = found.binds.get(&v).map_or(&[][..], Vec::as_slice);
            let displaced: Vec<&Bind> = binds
                .iter()
                .filter(|b| {
                    b.path.starts_with(live) && (b.at > s.at || shares_loop(&b.path, &s.path, live))
                })
                .collect();
            let looped = displaced.iter().any(|b| in_loop(&b.path, live));
            if s.kept || displaced.iter().all(|b| b.waits) {
                continue;
            }
            let wait = vars.add_temp_var(&format!("__fwait_{name}"), &vars.tp(v).clone());
            waits.insert(wait);
            let block = live.last().map_or(0, |b| b.0);
            if looped {
                // A pass may displace this closure or another pass's: it is kept from the call on.
                replace(code, s.bind, &mut |call| {
                    Value::Insert(vec![call, v_set(wait, Value::Var(v))])
                });
            } else if let Some(b) = displaced.iter().find(|b| !b.waits) {
                replace(code, b.node, &mut |bind| {
                    Value::Insert(vec![v_set(wait, Value::Var(v)), bind])
                });
            }
            declare(code, block, wait);
            return true;
        }
        if !vars.is_argument(v)
            && found
                .sites
                .iter()
                .all(|o| o.holder != Some(v) || o.node == s.node)
            && only_called(
                code,
                v,
                found
                    .sites
                    .iter()
                    .filter(|o| o.holder == Some(v) && o.arg.is_some())
                    .count(),
                vars,
            )
            && dead_after_each(code, &[v], &|n| addr(n) == s.node)
            && builds_given(v, data, vars, code, false).is_some()
        {
            replace(code, s.node, &mut |call| {
                Value::Call(adopt, vec![call, Value::Var(v)])
            });
            return true;
        }
    }
    false
}

/// Is one of the blocks inside `outer` a loop?
fn in_loop(path: &Path, outer: &Path) -> bool {
    path[outer.len()..].iter().any(|b| b.1)
}

/// Do both lie in one loop inside `outer`?
fn shares_loop(a: &Path, b: &Path, outer: &Path) -> bool {
    b.starts_with(outer)
        && a[outer.len()..]
            .iter()
            .zip(&b[outer.len()..])
            .take_while(|(x, y)| x == y)
            .any(|(x, _)| x.1)
}

/// The type of a closure written in place at `s`'s argument.
fn operand_type(code: &Value, s: &Site, vars: &Function, data: &Data) -> Type {
    let mut tp = Type::Void;
    code.walk(&mut |n| {
        if addr(n) == s.node
            && let Some(i) = s.arg
        {
            tp = param_type(n, i, vars, data).unwrap_or(Type::Void);
            if let Value::Call(_, args) | Value::CallRef(_, args) = n.unspan()
                && let Value::Block(b) = args[i].unspan()
                && matches!(b.result.base(), Type::Function(..))
            {
                tp = b.result.clone();
            }
        }
    });
    tp
}

fn param_type(call: &Value, i: usize, vars: &Function, data: &Data) -> Option<Type> {
    match call.unspan() {
        Value::Call(d, _) => data.def(*d).attributes().get(i).map(|a| a.typedef.clone()),
        Value::CallRef(f, _) => match vars.tp(*f).base() {
            Type::Function(params, ..) => params.get(i).cloned(),
            _ => None,
        },
        _ => None,
    }
}

fn generator_call(n: &Value, vars: &Function, data: &Data) -> bool {
    match n.unspan() {
        Value::Call(d, _) => {
            data.loft_defined(*d)
                && !data.is_native_callee(*d)
                && matches!(data.def(*d).returned.base(), Type::Iterator(..))
        }
        Value::CallRef(f, _) => matches!(vars.tp(*f).base(), Type::Function(_, ret, ..)
            if matches!(ret.base(), Type::Iterator(..))),
        _ => false,
    }
}

/// A fn value that names a function and holds no closure.
fn plain_fn(n: &Value) -> bool {
    match n.unspan() {
        Value::FnRef(_, record, _) => *record == u16::MAX,
        Value::Null | Value::Int(_) | Value::Long(_) => true,
        _ => false,
    }
}

/// Name a closure written in place, `{own = fn() {…}; adopt(g(own), own)}`, for the frame to take.
fn own_name(code: &mut Value, s: &Site, own: u16, adopt: u32) -> bool {
    let mut done = false;
    replace(code, s.node, &mut |mut call| {
        let value = match (&mut call, s.arg) {
            (Value::Call(_, args) | Value::CallRef(_, args), Some(i)) => {
                std::mem::replace(&mut args[i], Value::Var(own))
            }
            _ => return call,
        };
        done = true;
        v_block(
            vec![
                v_set(own, value),
                Value::Call(adopt, vec![call, Value::Var(own)]),
            ],
            s.answer.clone(),
            "fn_call_tmp",
        )
    });
    done
}

/// Replace the node at `at` by what `f` makes of it.
fn replace(code: &mut Value, at: usize, f: &mut impl FnMut(Value) -> Value) {
    fn go(n: &mut Value, at: usize, f: &mut impl FnMut(Value) -> Value, done: &mut bool) {
        if *done {
            return;
        }
        if let Value::Span(b) = n {
            return go(&mut b.1, at, f, done);
        }
        if std::ptr::from_ref(n) as usize == at {
            *done = true;
            let old = std::mem::replace(n, Value::Null);
            *n = f(old);
            return;
        }
        n.for_each_child_mut(&mut |c| go(c, at, f, done));
    }
    go(code, at, f, &mut false);
}

/// `wait = null` at the start of the block at `block`, which releases it at its end.
fn declare(code: &mut Value, block: usize, wait: u16) {
    if let Value::Block(b) | Value::Loop(b) = code
        && std::ptr::from_ref(b.as_ref()) as usize == block
    {
        b.operators.insert(0, v_set(wait, Value::Null));
        return;
    }
    code.for_each_child_mut(&mut |c| declare(c, block, wait));
}

/// Is `v` only bound and called, but for the `handed` arguments of one generator call?
fn only_called(code: &Value, v: u16, handed: usize, vars: &Function) -> bool {
    let mut reads = 0usize;
    code.walk(&mut |n| {
        reads += usize::from(match n.unspan() {
            Value::Var(x) | Value::FnRef(_, x, _) | Value::FnRefDnr(x) => *x == v,
            _ => false,
        });
    });
    !vars.is_captured(v) && reads == handed
}

/// The closure records whose closure a generator frame of this body takes
/// ([`super::closure_keep::builds_given`]).
pub(super) fn given_builds(data: &Data, vars: &Function, code: &Value) -> HashMap<u16, Vec<u16>> {
    let adopt = data.def_nr("OpCoroutineAdopt");
    let mut taken: Vec<u16> = Vec::new();
    code.walk(&mut |n| {
        if let Value::Call(d, args) = n.unspan()
            && *d == adopt
            && let Some(Value::Var(v)) = args.get(1).map(Value::unspan)
        {
            taken.push(*v);
        }
    });
    taken
        .into_iter()
        .filter_map(|v| builds_given(v, data, vars, code, false))
        .flatten()
        .collect()
}

impl Found {
    /// Does the handle of `s` stay a local that ends no later than the block `v` is bound in,
    /// or than the statement for a closure written in place?
    fn stays(&self, s: &Site, v: Option<u16>) -> bool {
        let Some(h) = s.handle else {
            return false;
        };
        let (Some(handle), false) = (self.home.get(&h), self.leaves.contains(&h)) else {
            return false;
        };
        match v {
            Some(v) => self.home.get(&v).is_none_or(|p| handle.starts_with(p)),
            None => true,
        }
    }

    fn walk(
        &mut self,
        n: &Value,
        vars: &Function,
        data: &Data,
        adopt: u32,
        waits: &HashSet<u16>,
        path: &mut Path,
    ) {
        let n = n.unspan();
        self.at += 1;
        match n {
            Value::Block(b) | Value::Loop(b) => {
                path.push((
                    std::ptr::from_ref(b.as_ref()) as usize,
                    matches!(n, Value::Loop(_)),
                ));
                for op in &b.operators {
                    self.walk(op, vars, data, adopt, waits, path);
                }
                path.pop();
                return;
            }
            Value::Insert(ops) if matches!(ops.last(), Some(Value::Set(w, _)) if waits.contains(w)) =>
            {
                self.kept = true;
                self.walk(&ops[0], vars, data, adopt, waits, path);
                self.kept = false;
                return;
            }
            Value::Insert(ops) if matches!(ops.first(), Some(Value::Set(w, _)) if waits.contains(w)) =>
            {
                if let [_, bind] = ops.as_slice()
                    && let Value::Set(v, val) = bind.unspan()
                {
                    self.bind(*v, bind, path, true);
                    self.walk(val, vars, data, adopt, waits, path);
                }
                return;
            }
            Value::Set(v, val) => {
                self.bind(*v, n, path, matches!(val.unspan(), Value::Null));
                if generator_call(val, vars, data) {
                    self.at += 1;
                    self.site(val, Some((*v, addr(n))), vars, data, path);
                    val.unspan()
                        .for_each_child(&mut |c| self.walk(c, vars, data, adopt, waits, path));
                    return;
                }
            }
            // A call whose frame has taken a closure.
            Value::Call(d, args) if *d == adopt => {
                let (mut call, mut taken) = (n, Vec::new());
                while let Value::Call(d, args) = call
                    && *d == adopt
                {
                    if let Some(Value::Var(v)) = args.get(1).map(Value::unspan) {
                        taken.push(*v);
                    }
                    call = args[0].unspan();
                }
                // The other closures the call reads are still to place.
                let first = self.sites.len();
                self.site(call, None, vars, data, path);
                let mut at = 0;
                self.sites.retain(|s| {
                    at += 1;
                    at <= first || s.holder.is_none_or(|v| !taken.contains(&v))
                });
                call.for_each_child(&mut |c| self.walk(c, vars, data, adopt, waits, path));
                return;
            }
            Value::Call(d, args) => {
                let name = data.def(*d).name();
                if name.starts_with("OpCoroutineNext")
                    || name == "OpCoroutineExhausted"
                    || name.starts_with("OpCursor")
                {
                    for a in args {
                        if !matches!(a.unspan(), Value::Var(_)) {
                            self.walk(a, vars, data, adopt, waits, path);
                        }
                    }
                    return;
                }
            }
            Value::Var(v) => {
                self.leaves.insert(*v);
            }
            _ => {}
        }
        if generator_call(n, vars, data) {
            self.site(n, None, vars, data, path);
        }
        n.for_each_child(&mut |c| self.walk(c, vars, data, adopt, waits, path));
    }

    fn bind(&mut self, v: u16, n: &Value, path: &Path, waits: bool) {
        self.home.entry(v).or_insert_with(|| path.clone());
        self.binds.entry(v).or_default().push(Bind {
            node: addr(n),
            at: self.at,
            path: path.clone(),
            waits,
        });
    }

    fn site(
        &mut self,
        n: &Value,
        handle: Option<(u16, usize)>,
        vars: &Function,
        data: &Data,
        path: &Path,
    ) {
        let answer = match n.unspan() {
            Value::Call(d, _) => data.def(*d).returned.clone(),
            Value::CallRef(f, _) => match vars.tp(*f).base() {
                Type::Function(_, ret, ..) => (**ret).clone(),
                _ => return,
            },
            _ => return,
        };
        let mut add = |arg: Option<usize>, holder: Option<u16>| {
            self.sites.push(Site {
                node: addr(n),
                bind: handle.map_or(addr(n), |h| h.1),
                kept: self.kept,
                at: self.at,
                path: path.clone(),
                handle: handle.map(|h| h.0),
                arg,
                holder,
                answer: answer.clone(),
            });
        };
        if let Value::CallRef(f, _) = n.unspan() {
            add(None, Some(*f));
        }
        let (Value::Call(_, args) | Value::CallRef(_, args)) = n.unspan() else {
            return;
        };
        for (i, a) in args.iter().enumerate() {
            let is_fn = |t: &Type| matches!(t.base(), Type::Function(..));
            match a.unspan() {
                Value::Var(x) if is_fn(vars.tp(*x)) => add(Some(i), Some(*x)),
                Value::Var(_) => {}
                other
                    if !plain_fn(other)
                        && param_type(n, i, vars, data).is_some_and(|t| is_fn(&t)) =>
                {
                    add(Some(i), None);
                }
                _ => {}
            }
        }
    }
}
