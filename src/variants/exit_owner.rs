// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` (loft#3441) — a function made a value that builds several closures over one it
//! was handed.
//!
//! `fn w(f) { a = fn() { f() }; b = fn() { f() + 1 }; if c() { a } else { b } }`: the record of
//! one closure can own `f` from its build on (`variants::captured_once`), and of two only the one
//! that leaves may.  So ownership is given where the function is left: ahead of `return a`, `a`'s
//! record takes `f`; an exit that answers neither leaves `f` to the frame, which releases it.  A
//! closure built in the exit itself takes it there.  What an exit answers is read from the text
//! (`variants::exit_by_arm` writes one exit per arm), and nothing is asked at run time.

use super::closure_captured;
use crate::data::{Data, Definition, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

const BUILD: &str = "fn_ref_with_closure";

/// Where the closures built over one parameter take it.
#[derive(Default)]
pub(super) struct Exits {
    /// The records built in an exit: they own it from the build on.
    built: HashSet<u16>,
    /// The record of each closure a local holds up to an exit that answers the local.
    named: HashMap<u16, u16>,
    /// An exit leaves with the parameter, or with what a call it is handed to answers.
    itself: bool,
}

struct Walk<'a> {
    set_slot: u32,
    closure_of: u32,
    p: u16,
    slot: String,
    data: &'a Data,
    vars: &'a Function,
    out: Exits,
    /// How often each local is given a value.
    binds: HashMap<u16, usize>,
    /// Locals read as a value other than as what an exit answers.
    read: HashSet<u16>,
    /// The closures over the parameter an exit names: at most one leaves there.
    in_exit: usize,
    /// The locals each exit names, and whether it names the parameter itself or a build over it.
    left: Vec<(Vec<u16>, bool)>,
    ok: bool,
}

impl Walk<'_> {
    fn names_p(&self, x: u16) -> bool {
        let (mut work, mut met) = (vec![x], Vec::new());
        while let Some(y) = work.pop() {
            if y == self.p {
                return true;
            }
            if y < self.vars.count() && !met.contains(&y) {
                met.push(y);
                work.extend(self.vars.tp(y).depend());
            }
        }
        false
    }

    /// An exit, answering `x`.
    fn exit(&mut self, x: &Value) {
        let read = std::mem::take(&mut self.read);
        let outer = std::mem::take(&mut self.in_exit);
        self.walk(x, None, false, true);
        self.ok &= self.in_exit <= 1;
        let mut named = Vec::new();
        x.walk(&mut |n| match n {
            Value::Var(a) | Value::FnRef(_, a, _) => named.push(*a),
            _ => {}
        });
        let itself = self.in_exit > 0 || named.contains(&self.p);
        self.out.itself |= named.contains(&self.p);
        self.left.push((named, itself));
        self.in_exit = outer;
        self.read = read;
    }

    fn walk(&mut self, n: &Value, to: Option<u16>, in_loop: bool, exit: bool) {
        let n = n.unspan();
        if let Some((record, x)) = closure_captured(n, self.set_slot, self.closure_of) {
            if x != self.p {
                self.ok &= !self.names_p(x);
                return;
            }
            self.ok &= !in_loop
                && matches!(self.vars.tp(record).base(), Type::Reference(r, _)
                    if self.data.attr(*r, &self.slot) != usize::MAX);
            if exit {
                self.in_exit += 1;
                self.out.built.insert(record);
            } else if let Some(a) = to {
                self.out.named.insert(a, record);
            } else {
                self.ok = false;
            }
            return;
        }
        match n {
            Value::Return(x) => self.exit(x),
            Value::Set(a, rhs) => {
                if !matches!(rhs.unspan(), Value::Null) {
                    *self.binds.entry(*a).or_default() += 1;
                }
                let build = matches!(rhs.unspan(), Value::Block(b) if b.name == BUILD);
                self.walk(rhs, build.then_some(*a), in_loop, exit);
            }
            Value::Var(a) | Value::FnRef(_, a, _) | Value::FnRefDnr(a) => {
                self.read.insert(*a);
            }
            Value::Loop(_) => n.for_each_child(&mut |c| self.walk(c, None, true, exit)),
            Value::Block(b) if b.name == BUILD => {
                // `exit_by_arm` leaves from inside the build an arm answers.
                let leaves = matches!(
                    b.operators.last().map(Value::unspan),
                    Some(Value::Return(_))
                );
                n.for_each_child(&mut |c| self.walk(c, to, in_loop && !leaves, exit || leaves));
                if leaves {
                    self.in_exit = 0;
                }
            }
            _ => n.for_each_child(&mut |c| self.walk(c, None, in_loop, exit)),
        }
    }
}

/// Where the closures `def`, whose body is `code` with one exit per arm, builds over its parameter
/// `p` take it; `None` where the text does not say which closure an exit leaves with.
fn exits(data: &Data, def_body: &crate::data::Body, code: &Value, p: u16) -> Option<Exits> {
    let vars = &def_body.variables;
    let mut w = Walk {
        set_slot: data.def_nr("OpSetDbRef"),
        closure_of: data.def_nr("OpFnRefClosure"),
        p,
        slot: format!("{}__own", vars.name(p)),
        data,
        vars,
        out: Exits::default(),
        binds: HashMap::default(),
        read: HashSet::default(),
        in_exit: 0,
        left: Vec::new(),
        ok: true,
    };
    if let Value::Block(b) = code.unspan()
        && let Some((last, before)) = b.operators.split_last()
    {
        for o in before {
            w.walk(o, None, false, false);
        }
        if has_left(last) || b.result == Type::Void {
            w.walk(last, None, false, false);
        } else {
            w.exit(last);
        }
    } else {
        return None;
    }
    let once = |a: &u16| w.binds.get(a) == Some(&1) && !w.read.contains(a) && !vars.is_captured(*a);
    // An exit leaves with one of them: beside another, or beside the parameter, which of the two
    // is to release it is not told.
    let alone = |(named, itself): &(Vec<u16>, bool)| {
        named.iter().filter(|a| w.out.named.contains_key(a)).count() + usize::from(*itself) <= 1
    };
    (w.ok && w.out.named.keys().all(once) && w.left.iter().all(alone)).then_some(w.out)
}

/// Written one exit per arm, a block around branches answers nothing itself.
fn has_left(last: &Value) -> bool {
    match last.unspan() {
        Value::Return(_) | Value::If(..) => true,
        Value::Block(l) => l.result == Type::Never,
        _ => false,
    }
}

fn by_arm(code: &Value) -> Value {
    let mut code = code.clone();
    super::exit_by_arm(&mut code);
    code
}

/// Can each exit of `def` say which closure over its parameter `p` it leaves with?
pub(super) fn told(data: &Data, def: &Definition, def_body: &crate::data::Body, p: u16) -> bool {
    exits(data, def_body, &by_arm(&def_body.code), p).is_some()
}

/// Is ownership of `p` given at the exits of `def`, though one closure alone is built over it?
/// Where another exit leaves with `p` itself, `if c { wrap(f) } else { a }`, the record of `a`
/// may not own it from its build on: released on the way out, it would take `f` along.
pub(super) fn beside_itself(data: &Data, def: &Definition, def_body: &crate::data::Body, p: u16) -> bool {
    exits(data, def_body, &by_arm(&def_body.code), p).is_some_and(|e| e.itself && !e.named.is_empty())
}

/// [`Exits`] of parameter `p`, for [`take`].
pub(super) fn plan(data: &Data, def: &Definition, def_body: &crate::data::Body, p: u16) -> Exits {
    exits(data, def_body, &by_arm(&def_body.code), p).unwrap_or_default()
}

/// Let each closure that leaves take `own`, the parameter's closure: `give(record)` is the
/// statement that writes the owner slot of `record`.
pub(super) fn take(
    code: &mut Value,
    exits: &Exits,
    (set_slot, closure_of): (u32, u32),
    give: &impl Fn(u16) -> Option<Value>,
) {
    // The closure an exit names, answered or handed on, goes with what its record holds.
    let answers = |x: &Value| {
        let mut record = None;
        x.walk(&mut |n| {
            if let Value::Var(a) = n {
                record = record.or(exits.named.get(a).copied());
            }
        });
        record.and_then(give)
    };
    fn visit(
        n: &mut Value,
        exits: &Exits,
        ops: (u32, u32),
        give: &impl Fn(u16) -> Option<Value>,
        answers: &impl Fn(&Value) -> Option<Value>,
    ) {
        if let Value::Return(x) = n.unspan()
            && let Some(taken) = answers(x)
        {
            let leave = std::mem::replace(n, Value::Null);
            *n = Value::Insert(vec![taken, leave]);
            return;
        }
        if let Value::Block(b) = n {
            let mut i = 0;
            while i < b.operators.len() {
                if let Some((record, _)) = closure_captured(&b.operators[i], ops.0, ops.1)
                    && exits.built.contains(&record)
                    && let Some(taken) = give(record)
                {
                    b.operators.insert(i + 1, taken);
                    i += 1;
                }
                i += 1;
            }
        }
        n.for_each_child_mut(&mut |c| visit(c, exits, ops, give, answers));
    }
    visit(code, exits, (set_slot, closure_of), give, &answers);
    if let Value::Block(b) = code.unspan_mut()
        && let Some(last) = b.operators.last()
        && !has_left(last)
        && let Some(taken) = answers(last)
    {
        let at = b.operators.len() - 1;
        b.operators.insert(at, taken);
    }
}
