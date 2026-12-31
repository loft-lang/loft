// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-TextAppend` — which `o.s += t` writes only `t`, behind the text the field holds.
//!
//! The parser spells `o.s += t` as a read of the whole field into a work text, the appends on
//! that work text and a write of it back, so a text built by n appends copies O(n²) bytes.
//! Here a work text is ACCEPTED when it may start empty and so collect `t` alone, for
//! `OpSetTextAppend` to write behind the field's own text.  That is the same answer only where
//! evaluating `t` cannot change what the field holds or which place it is: the old spelling
//! reads the field before `t` runs, the new one after it.
//!
//! [`super::text_replace`] asks this on the settled bodies and rewrites the accepted sites.
//! `LOFT_NO_TEXT_APPEND=1` accepts none.

use super::text_replace::Facts;
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::FxHashSet as HashSet;
use crate::pure_reuse::{own_writes, reads_only, root};
use crate::variables::Function;

/// The operators a site is spelled with.
#[derive(Clone, Copy)]
pub(super) struct Ops {
    pub read: u32,
    pub replace: u32,
    pub set: u32,
}

/// What one function's body is walked for: `holder` is the owner of the field's record at a
/// site, `None` while a callee's body is walked; `place` holds the variables the field's place
/// reads.
struct Walk<'a> {
    data: &'a Data,
    vars: &'a Function,
    facts: &'a Facts<'a>,
    quiet: &'a HashSet<u32>,
    holder: Option<u16>,
    place: &'a [u16],
}

fn has_body(data: &Data, d: u32) -> bool {
    (d as usize) < data.definitions.len()
        && matches!(data.def(d).def_type, DefType::Function)
        && !matches!(data.body(d).code(), Value::Null)
}

fn is_text_var(vars: &Function, v: u16) -> bool {
    matches!(vars.tp(v).base(), Type::Text(_))
}

/// The variable an argument names, through the stack reference a `&` hand-over makes.
fn stack_root(data: &Data, v: &Value) -> Option<u16> {
    if let Value::Call(d, args) = v.unspan()
        && data.def(*d).name() == "OpCreateStack"
        && let Some(a) = args.first()
    {
        return root(a, data);
    }
    root(v, data)
}

impl Walk<'_> {
    /// May the code write what `v` names without touching anything the field's holder can see:
    /// a text of its own, a buffer the caller handed in for the answer, a record a local owns.
    fn own_target(&self, v: Option<u16>) -> bool {
        let Some(v) = v else { return false };
        if is_text_var(self.vars, v) || self.vars.label(v).starts_with("__") {
            return true;
        }
        if matches!(self.vars.tp(v).base(), Type::RefVar(_)) {
            return false;
        }
        self.facts.owner_of(v).is_some_and(|o| {
            Some(o) != self.holder
                && (!self.vars.is_argument(o) || self.vars.label(o).starts_with("__"))
        })
    }

    /// Can evaluating `v` do more than answer a value and fill what is its own?  Every form not
    /// named answers yes, which keeps the old spelling.
    fn noisy(&self, v: &Value) -> bool {
        v.any_node(&mut |n| match n {
            Value::Call(d, args) => self.noisy_call(*d, args),
            Value::Set(v, _) => {
                self.place.contains(v)
                    || (matches!(self.vars.tp(*v).base(), Type::RefVar(_))
                        && !self.vars.label(*v).starts_with("__"))
            }
            Value::TuplePut(v, ..) => self.place.contains(v),
            Value::CallRef(..) | Value::Yield(_) | Value::Parallel(_) | Value::Iter(..) => true,
            _ => false,
        })
    }

    fn noisy_call(&self, d: u32, args: &[Value]) -> bool {
        let data = self.data;
        let def = data.def(d);
        let name = def.name();
        if name == "OpCreateStack" {
            return args
                .first()
                .and_then(|a| root(a, data))
                .is_none_or(|v| self.place.contains(&v));
        }
        if has_body(data, d) {
            // What the callee fills is this body's own to give.
            return !self.quiet.contains(&d)
                || def.attributes().iter().zip(args).any(|(a, arg)| {
                    a.name.starts_with("__") && !self.own_target(stack_root(data, arg))
                });
        }
        if matches!(name, "OpGetFile" | "OpGetDir" | "OpGetFileText") {
            return true;
        }
        if reads_only(name)
            || crate::shared_call::pure_native(data, d)
            || name.starts_with("OpFree")
        {
            return false;
        }
        match own_writes(name) {
            Some([Some(t), None]) => args.get(t).is_none_or(|a| !self.own_target(root(a, data))),
            _ => true,
        }
    }
}

/// The functions a call of which changes nothing its caller can see but its answer: the
/// greatest fixpoint, so a recursive one holds when its own calls keep the property.  A
/// function that takes a `&` of the program's own is none.
fn quiet_functions(data: &Data) -> HashSet<u32> {
    let cands: Vec<u32> = (0..data.definitions())
        .filter(|&d| {
            has_body(data, d)
                && !data.def(d).attributes().iter().any(|a| {
                    matches!(a.typedef.base(), Type::RefVar(_)) && !a.name.starts_with("__")
                })
        })
        .collect();
    crate::fixpoint::solve(&cands, crate::fixpoint::Fixpoint::Greatest, |d, quiet| {
        let def = data.def(d);
        let def_body = data.body(d);
        let walk = Walk {
            data,
            vars: &def_body.variables,
            facts: &Facts::of(&def_body.variables),
            quiet,
            holder: None,
            place: &[],
        };
        !walk.noisy(def_body.code())
    })
}

/// How often `v` is named in `n`; a release of it is not counted.
fn mentions(data: &Data, n: &Value, v: u16) -> usize {
    let n = n.unspan();
    match n {
        Value::Var(x) => return usize::from(*x == v),
        Value::Call(d, _) if data.def(*d).name() == "OpFreeText" => return 0,
        _ => {}
    }
    let mut count = usize::from(matches!(n, Value::Set(x, _) if *x == v));
    n.for_each_child(&mut |c| count += mentions(data, c, v));
    count
}

/// How often `n` names `v` as the text it appends to, or asks whether it is null.
fn appends_to(data: &Data, n: &Value, v: u16) -> usize {
    let mut count = 0;
    n.walk(&mut |n| {
        if let Value::Call(d, args) = n
            && let name = data.def(*d).name()
            && (name.starts_with("OpAppend")
                || name.starts_with("OpFormat")
                || name == "OpConvBoolFromText")
            && let Some(Value::Var(x)) = args.first().map(Value::unspan)
            && *x == v
        {
            count += 1;
        }
    });
    count
}

/// Is the place read by plain reads alone, its variables added to `out`?
fn plain_place(data: &Data, v: &Value, out: &mut Vec<u16>) -> bool {
    match v.unspan() {
        Value::Var(x) => {
            out.push(*x);
            true
        }
        Value::Int(_) | Value::Long(_) => true,
        Value::Call(d, args) => {
            let name = data.def(*d).name();
            name.starts_with("Op")
                && reads_only(name)
                && args.iter().all(|a| plain_place(data, a, out))
        }
        _ => false,
    }
}

/// The work texts of `d` that may start empty; `quiet` is filled at the first site whose right
/// side calls a function.
pub(super) fn accepted(
    data: &Data,
    d: u32,
    ops: Ops,
    facts: &Facts<'_>,
    quiet: &mut Option<HashSet<u32>>,
) -> HashSet<u16> {
    let def = data.def(d);
    let def_body = data.body(d);
    let mut out = HashSet::default();
    def_body.code().walk(&mut |n| {
        let list = match n {
            Value::Block(b) | Value::Loop(b) => &b.operators,
            Value::Insert(items) => items,
            _ => return,
        };
        for (i, op) in list.iter().enumerate() {
            if let Value::Set(w, read) = op.unspan()
                && let Value::Call(r, from) = read.unspan()
                && *r == ops.read
                && let [at, off] = &from[..]
                && is_text_var(&def_body.variables, *w)
                && !def_body.variables.is_argument(*w)
                && let Some(len) = write_back(&list[i + 1..], *w, at, off, ops)
                && holds(data, d, &list[i + 1..=i + len], *w, at, facts, quiet)
            {
                out.insert(*w);
            }
        }
    });
    out
}

/// How many statements stand before the one that writes `w` back to the place it was read from.
fn write_back(rest: &[Value], w: u16, at: &Value, off: &Value, ops: Ops) -> Option<usize> {
    rest.iter()
        .enumerate()
        .find_map(|(j, s)| match s.unspan() {
            Value::Call(d, args)
                if (*d == ops.replace || *d == ops.set)
                    && args.len() == 3
                    && matches!(args[2].unspan(), Value::Var(x) if *x == w) =>
            {
                Some((args[0] == *at && args[1] == *off).then_some(j))
            }
            _ => None,
        })?
}

/// Do the statements between the read and the write leave the field and its place as they are?
fn holds(
    data: &Data,
    d: u32,
    middle: &[Value],
    w: u16,
    at: &Value,
    facts: &Facts<'_>,
    quiet: &mut Option<HashSet<u32>>,
) -> bool {
    let def = data.def(d);
    let def_body = data.body(d);
    let mut place = Vec::new();
    if !plain_place(data, at, &mut place) {
        return false;
    }
    let Some(holder) =
        crate::use_analysis::place_root(at, data).and_then(|root| facts.owner_of(root))
    else {
        return false;
    };
    // Every other mention of the work text is one of the appends between the two.
    let named: usize = middle.iter().map(|s| mentions(data, s, w)).sum();
    let appended: usize = middle.iter().map(|s| appends_to(data, s, w)).sum();
    if named != appended || mentions(data, def_body.code(), w) != named + 2 {
        return false;
    }
    let calls = middle
        .iter()
        .any(|s| s.any_node(&mut |n| matches!(n, Value::Call(d, _) if has_body(data, *d))));
    if calls && quiet.is_none() {
        *quiet = Some(quiet_functions(data));
    }
    let none = HashSet::default();
    let walk = Walk {
        data,
        vars: &def_body.variables,
        facts,
        quiet: quiet.as_ref().unwrap_or(&none),
        holder: Some(holder),
        place: &place,
    };
    !middle.iter().any(|s| walk.noisy(s))
}
