// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@C187`, `@FR-B-Ref-Reshape` — the functions a FUNCTION-VALUE PARAMETER may hold, read off
//! every call in the program.
//!
//! A callee that calls through its own parameter `visit` (`fn walk(b: B, visit: fn(B) -> …)`)
//! cannot see which function it calls, and the disturbance analysis took such a call to grow
//! or remove from every heap value it hands on.  But the program's calls say what `visit` is:
//! each one hands it a named function, or hands on a function-value parameter of its own
//! (`walk` recursing with `visit`, `walk_all` calling `walk`).  Where every hand-over, through
//! every such forwarding, is a named function with nothing captured, the parameter holds one of
//! those functions and no other, so a call through it answers with their facts, as a local that
//! holds one function does (@C187).  Anything else — a lambda with captures, a local, a field, a
//! call's answer — a function taken as a value itself, whose calls no index can see, and a
//! function a later load may call (`pub`, or from an interactive source) leave the parameter
//! one that may hold any.

use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};

/// One program's calls, indexed by callee, and the functions it takes as values.
pub(super) struct FnParamTargets<'a> {
    data: &'a Data,
    /// callee → every (caller, the call's arguments).
    calls: HashMap<u32, Vec<(u32, &'a [Value])>>,
    /// Every definition the program may hold as a value ([`note_taken`]): a call through such
    /// a value has callers the index cannot see, with the definition that takes it first.
    /// Over-collecting only answers `None` more often.
    taken: HashMap<u32, u32>,
    memo: HashMap<(u32, u16), Option<Vec<u32>>>,
}

impl<'a> FnParamTargets<'a> {
    pub(super) fn new(data: &'a Data) -> Self {
        let mut calls: HashMap<u32, Vec<(u32, &'a [Value])>> = HashMap::default();
        let mut taken: HashMap<u32, u32> = HashMap::default();
        for d_nr in 0..data.definitions() {
            let def = data.def(d_nr);
            let def_body = data.body(d_nr);
            if !def.is_loft_defined(def_body) {
                continue;
            }
            def_body.code.walk(&mut |v| {
                if let Value::Call(callee, args) = v {
                    calls
                        .entry(*callee)
                        .or_default()
                        .push((d_nr, args.as_slice()));
                }
            });
            note_taken(
                data,
                d_nr,
                &def_body.code,
                matches!(def.returned().base(), Type::Function(..)),
                &mut taken,
            );
        }
        FnParamTargets {
            data,
            calls,
            taken,
            memo: HashMap::default(),
        }
    }

    /// The function a call argument names by itself — a function handed by name with nothing
    /// captured — or `None`.
    fn named(&self, arg: &Value) -> Option<u32> {
        let d = match arg.unspan() {
            Value::Int(d) => u32::try_from(*d).ok()?,
            Value::FnRef(d, clos, _) if *clos == u16::MAX => u32::try_from(*d).ok()?,
            _ => return None,
        };
        (d < self.data.definitions()
            && self.data.def_type(d) == DefType::Function
            && self.data.loft_defined(d))
        .then_some(d)
    }

    /// The functions parameter `p` of `d_nr` may hold, or `None` where it may hold any.  The
    /// parameters that forward into it (a caller handing on its own function-value parameter)
    /// form one set, every member of which may hold the union of what is handed to any member
    /// by name; read as that set, a cycle of forwardings (`walk` → `walk_all` → `walk`) needs
    /// no fixpoint.
    pub(super) fn targets(&mut self, d_nr: u32, p: u16) -> Option<Vec<u32>> {
        if let Some(known) = self.memo.get(&(d_nr, p)) {
            return known.clone();
        }
        let answer = self.resolve(d_nr, p);
        self.memo.insert((d_nr, p), answer.clone());
        answer
    }

    fn resolve(&self, d_nr: u32, p: u16) -> Option<Vec<u32>> {
        let answer = self.resolve_why(d_nr, p);
        if crate::env_once!(std::env::var_os("LOFT_TRACE_FN_PARAM_TARGETS").is_some()) {
            let name = |d: u32| self.data.def(d).name().to_string();
            match &answer {
                Ok(ts) => eprintln!(
                    "fn-param-targets {}#{p}: {}",
                    name(d_nr),
                    ts.iter().map(|t| name(*t)).collect::<Vec<_>>().join(", ")
                ),
                Err(why) => eprintln!("fn-param-targets {}#{p}: any — {why}", name(d_nr)),
            }
        }
        answer.ok()
    }

    /// [`Self::resolve`], with the reason a parameter may hold any.
    fn resolve_why(&self, d_nr: u32, p: u16) -> Result<Vec<u32>, String> {
        let name = |d: u32| self.data.def(d).name().to_string();
        let mut seen: HashSet<(u32, u16)> = HashSet::default();
        let mut todo = vec![(d_nr, p)];
        let mut out: Vec<u32> = Vec::new();
        while let Some((d, q)) = todo.pop() {
            if !seen.insert((d, q)) {
                continue;
            }
            let function = &self.data.body(d).variables;
            if let Some(&taker) = self.taken.get(&d) {
                return Err(format!(
                    "{} is taken as a value in {}",
                    name(d),
                    name(taker)
                ));
            }
            // Only a CLOSED set of callers answers: a `pub` function is called from outside the
            // file its frame is settled with (a library settled and cached on its own), and an
            // interactive source (`<repl>`, `<app>`, `<host>`) gains calls in a later round,
            // after the frames of this one are settled.  A private function's callers are all
            // in its own file, refused anywhere else.
            let def = self.data.def(d);
            if def.pub_visible || def.position.file.as_str().starts_with('<') {
                return Err(format!(
                    "{} may be called from where this load cannot see",
                    name(d)
                ));
            }
            if !function.is_argument(q) || !matches!(function.tp(q).base(), Type::Function(..)) {
                return Err(format!("{}#{q} is no function-value parameter", name(d)));
            }
            let Some(calls) = self.calls.get(&d) else {
                return Err(format!("{} has no call", name(d)));
            };
            for &(caller, args) in calls {
                let Some(arg) = args.get(usize::from(q)) else {
                    return Err(format!(
                        "a call of {} in {} has no argument {q}",
                        name(d),
                        name(caller)
                    ));
                };
                if let Some(t) = self.named(arg) {
                    if !out.contains(&t) {
                        out.push(t);
                    }
                    continue;
                }
                match arg.unspan() {
                    Value::Var(v) if self.data.body(caller).variables.is_argument(*v) => {
                        todo.push((caller, *v));
                    }
                    other => {
                        return Err(format!(
                            "{} hands {} argument {q} as {:.80}",
                            name(caller),
                            name(d),
                            format!("{other:?}")
                        ));
                    }
                }
            }
        }
        Ok(out)
    }
}

/// The definitions `code` may hold as a function VALUE.  A function handed by name is spelled
/// as its number, `Int(d)`, wherever a function value goes — a call's argument, a bind, a
/// return, a tuple item, a branch's answer — and a capturing one as `FnRef(d, …)`.  An integer
/// is left out only in a slot whose type says it is no function: an argument of a parameter
/// that is not one (every operator's integer operand), a bind to a variable that is not one,
/// a return from a function that does not answer one, or its body's last value — and a branch's
/// answer or a block's last value in such a slot, since they stand in it.  Anywhere else it counts, so a literal that
/// happens to equal a definition's number makes that definition opaque, never the other way
/// round; the slot is carried through a branch so that a constant a program writes there does
/// not make a program it does not touch refused.  (`FnRefDnr` names a VARIABLE holding a fn-ref, not a definition.)
fn note_taken(
    data: &Data,
    d_nr: u32,
    code: &Value,
    returns_fn: bool,
    taken: &mut HashMap<u32, u32>,
) {
    fn visit(
        data: &Data,
        d_nr: u32,
        n: &Value,
        fn_slot: Option<bool>,
        returns_fn: bool,
        taken: &mut HashMap<u32, u32>,
    ) {
        let function = &data.body(d_nr).variables;
        match n {
            Value::Span(_) => {
                n.for_each_child(&mut |c| visit(data, d_nr, c, fn_slot, returns_fn, taken));
            }
            Value::Int(d) => {
                if fn_slot != Some(false)
                    && let Ok(d) = u32::try_from(*d)
                {
                    taken.entry(d).or_insert(d_nr);
                }
            }
            Value::FnRef(d, _, _) => {
                if let Ok(d) = u32::try_from(*d) {
                    taken.entry(d).or_insert(d_nr);
                }
                n.for_each_child(&mut |c| visit(data, d_nr, c, None, returns_fn, taken));
            }
            Value::Call(callee, args) => {
                // An operand past the declared ones is an operator's own (a field read's type
                // number), so it is a number and no function.
                let params = data.def(*callee).attributes();
                for (i, a) in args.iter().enumerate() {
                    let slot = params
                        .get(i)
                        .is_some_and(|p| matches!(p.typedef.base(), Type::Function(..)));
                    visit(data, d_nr, a, Some(slot), returns_fn, taken);
                }
            }
            Value::Set(v, rhs) => {
                let slot = Some(matches!(function.tp(*v).base(), Type::Function(..)));
                visit(data, d_nr, rhs, slot, returns_fn, taken);
            }
            Value::Return(x) => visit(data, d_nr, x, Some(returns_fn), returns_fn, taken),
            // A branch's answer and a block's last value stand in the slot the `if` or the
            // block stands in; a condition is a boolean.
            Value::If(c, t, e) => {
                visit(data, d_nr, c, Some(false), returns_fn, taken);
                visit(data, d_nr, t, fn_slot, returns_fn, taken);
                visit(data, d_nr, e, fn_slot, returns_fn, taken);
            }
            Value::Block(bl) => {
                let last = bl.operators.len().saturating_sub(1);
                for (i, op) in bl.operators.iter().enumerate() {
                    let slot = if i == last { fn_slot } else { None };
                    visit(data, d_nr, op, slot, returns_fn, taken);
                }
            }
            _ => n.for_each_child(&mut |c| visit(data, d_nr, c, None, returns_fn, taken)),
        }
    }
    // The body's last value is the function's answer.
    visit(data, d_nr, code, Some(returns_fn), returns_fn, taken);
}
