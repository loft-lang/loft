// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-E-Place`, `@FR-E-Left` — a written place behind a call that answers a link.
//!
//! `pick(c).l[i] = grow(c)` names its element through `pick`, which runs first and once.  The
//! address it answers cannot be kept over `grow`, which may move the list the element stands in.
//! So `pick` gets a second form (`pick@pl`) that does all `pick` does and answers nothing: it
//! hands out, by `&`, the positions and keys its answer was found by.  The write runs that form
//! where the call stood and names the place by its path, `c.rs[i0]!.l[i]`, which is found after
//! the operands and follows its element as any written place does (`place_follow`).
//!
//! What names no single path stays a call: exits that answer different places, a place below
//! a local or a record the call made, a key that is no number.

use super::place_follow::{Body, FOLLOWED, Ops, Stopped, simple, unwrapped};
use super::{Parser, Type, Value, v_block, v_set};
use crate::variables::Function;

const WHY: &str = "a link-path form (@FR-E-Place)";
const SHAPE: Stopped = "a link of another shape";

/// A place inside a function: the parameter it starts at, its path with each position and key a
/// [`Value::Var`] from [`HOLE`] on, and the type of each of those.
#[derive(Clone, PartialEq)]
pub(super) struct LinkPath {
    param: u16,
    path: Value,
    holes: Vec<Type>,
}

const HOLE: u16 = u16::MAX - 64;

/// The link call a path holds where it starts, `{ t = call; t }` with the block.
fn held_call<'v>(p: &Parser, v: &'v Value) -> Option<(u32, &'v [Value])> {
    match v.unspan() {
        Value::Call(d, args) if p.data.def(*d).returned_ref => Some((*d, args)),
        Value::Block(b) => match b.operators.as_slice() {
            [Value::Set(held, call), tail]
                if matches!(tail.unspan(), Value::Var(x) if x == held)
                    && matches!(call.unspan(), Value::Call(..)) =>
            {
                held_call(p, call)
            }
            _ => None,
        },
        _ => None,
    }
}

/// Where a path that starts at a link call holds it ([`held_call`]).
fn root_call<'v>(p: &Parser, v: &'v mut Value) -> Option<&'v mut Value> {
    if unwrapped(v).is_some() {
        let Value::Block(b) = v.unspan_mut() else {
            return None;
        };
        let Some(Value::Set(_, read)) = b.operators.first_mut() else {
            return None;
        };
        return root_call(p, read);
    }
    if held_call(p, v).is_some() {
        return Some(v);
    }
    match v {
        Value::Span(b) => root_call(p, &mut b.1),
        Value::Call(d, args) if crate::use_analysis::names_a_place(&p.data, *d) => {
            root_call(p, args.first_mut()?)
        }
        _ => None,
    }
}

/// The place an argument names, `&` or not, where reading it again answers the same place:
/// fields below a name, and elements at a position held in a name while `alone`, no other
/// argument reaching their list.  `None` where it is anything else.
fn named(p: &Parser, arg: &Value, alone: bool) -> Option<Value> {
    if let Some((_, read, _)) = unwrapped(arg) {
        return named(p, read, alone);
    }
    match arg.unspan() {
        Value::Var(_) => Some(arg.unspan().clone()),
        Value::Call(d, args) => {
            let name = p.data.def(*d).name();
            if name == "OpCreateStack" {
                let [one] = args.as_slice() else {
                    return None;
                };
                return named(p, one, alone);
            }
            let again = name == "OpGetField" || alone && element_position(name).is_some();
            if !again || !args[1..].iter().all(simple) {
                return None;
            }
            let mut place = args.clone();
            place[0] = named(p, &args[0], alone)?;
            Some(Value::Call(*d, place))
        }
        _ => None,
    }
}

/// Which argument of an element read of a list is the position.
fn element_position(op: &str) -> Option<usize> {
    match op {
        "OpGetVector" | "OpGetVectorNullable" => Some(2),
        "OpVectorRef" | "OpVectorRefNullable" => Some(1),
        _ => None,
    }
}

/// `path` without the source positions it was read at, so two exits compare by what they name.
fn without_spans(path: &mut Value) {
    while let Value::Span(b) = path {
        *path = std::mem::replace(&mut b.1, Value::Null);
    }
    path.for_each_child_mut(&mut without_spans);
}

/// `path` with each variable written as `with` answers for it.
fn rename(path: &mut Value, with: &impl Fn(u16) -> Value) {
    if let Value::Var(v) = path {
        *path = with(*v);
    } else {
        path.for_each_child_mut(&mut |c| rename(c, with));
    }
}

/// The variable the place `v` starts at.
fn path_root(p: &Parser, v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(x) => Some(*x),
        Value::Call(d, args) if crate::use_analysis::names_a_place(&p.data, *d) => {
            path_root(p, args.first()?)
        }
        _ => None,
    }
}

/// The value a hole has before the form fills it.
fn zero(tp: &Type) -> Value {
    match tp.base() {
        Type::Boolean => Value::Boolean(false),
        Type::Float => Value::Float(0.0),
        Type::Single => Value::Single(0.0),
        _ => Value::Int(0),
    }
}

/// What reading the exits of a body gathers, and where a form hands its answer out.
struct Exits<'a> {
    found: &'a mut Option<LinkPath>,
    out: Option<&'a [u16]>,
    ops: Ops,
    depth: u8,
}

impl Parser {
    /// Does `v` run a function the program wrote, or one nothing is known of?
    pub(super) fn runs_a_function(&self, v: &Value) -> bool {
        v.any_node(&mut |n| match n {
            Value::CallRef(..) => true,
            Value::Call(d, _) => {
                !self.data.def(*d).name().starts_with("Op")
                    && !crate::shared_call::pure_native(&self.data, *d)
            }
            _ => false,
        })
    }

    /// Does `path` start at a link call?
    pub(super) fn starts_at_a_link(&self, path: &Value) -> bool {
        root_call(self, &mut path.clone()).is_some()
    }

    /// Is the link call that `path` starts at owed its turn before `beside`, the operands that
    /// run after it?
    pub(super) fn link_acts_beside(&self, path: &Value, beside: &[Value]) -> bool {
        let mut path = path.clone();
        let Some(call) = root_call(self, &mut path) else {
            return false;
        };
        let Some((d, _)) = held_call(self, call) else {
            return false;
        };
        let acts = !crate::scopes::args::place_call_repeats(&self.data, d);
        *call = Value::Null;
        acts && (self.runs_a_function(&path) || beside.iter().any(|b| self.runs_a_function(b)))
    }

    /// `path` with the link call it starts at written as a path of its own.  With `front`, the
    /// call's form is made and its call put there; without, only the path is wanted.
    pub(super) fn past_link_call(
        &mut self,
        vars: &mut Function,
        path: &mut Value,
        mut front: Option<&mut Vec<Value>>,
        ops: Ops,
        depth: u8,
    ) -> Result<(), Stopped> {
        let this = std::mem::replace(path, Value::Null);
        let mut new = this.clone();
        let Some(call) = root_call(self, &mut new) else {
            *path = this;
            return Ok(());
        };
        let Some((d, mut args)) = held_call(self, call).map(|(d, args)| (d, args.to_vec())) else {
            *path = this;
            return Err(SHAPE);
        };
        let made = self.link_path(d, ops, depth).and_then(|link| {
            // The form takes the arguments the call had, and the path reads one of them again.
            let nth = usize::from(link.param);
            let alone = (self.data.def(d).attributes().iter().enumerate())
                .all(|(i, a)| i == nth || crate::data::is_scalar(a.typedef.base()));
            // What that argument names behind a link call of its own runs before this one.
            if args.get(nth).is_some_and(|a| self.starts_at_a_link(a)) {
                if args[..nth].iter().any(|a| self.runs_a_function(a)) {
                    return Err("a link into a link behind another argument");
                }
                self.past_link_call(vars, &mut args[nth], front.as_deref_mut(), ops, depth + 1)?;
            }
            let root = args
                .get(nth)
                .and_then(|a| named(self, a, alone))
                .ok_or("a link into an argument that is no name")?;
            let given: Vec<u16> = link
                .holes
                .iter()
                .map(|tp| {
                    let name = if *tp == crate::data::I32 {
                        &FOLLOWED[1..FOLLOWED.len() - 1]
                    } else {
                        "follow_key"
                    };
                    let v = vars.add_unique(name, tp, u16::MAX);
                    vars.defined(v);
                    v
                })
                .collect();
            if let Some(front) = front {
                let form = self.link_form(d, &link, ops, depth)?;
                let mut handed = args.clone();
                for (v, tp) in given.iter().zip(&link.holes) {
                    front.push(v_set(*v, zero(tp)));
                    handed.push(Value::Call(ops.create_stack, vec![Value::Var(*v)]));
                }
                front.push(Value::Call(form, handed));
            }
            let mut at = link.path.clone();
            rename(&mut at, &|v| {
                if v >= HOLE {
                    Value::Var(given[usize::from(v - HOLE)])
                } else {
                    root.clone()
                }
            });
            Ok(at)
        });
        match made {
            Ok(at) => {
                *call = at;
                *path = new;
                Ok(())
            }
            Err(why) => {
                *path = this;
                Err(why)
            }
        }
    }

    /// The one path every exit of `d` answers.
    fn link_path(&mut self, d: u32, ops: Ops, depth: u8) -> Result<LinkPath, Stopped> {
        if depth > 4 {
            return Err("a link through too many calls");
        }
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        if matches!(def_body.code.unspan(), Value::Null) {
            return self.placed_link_path(d).ok_or(SHAPE);
        }
        if def
            .attributes()
            .iter()
            .any(|a| a.hidden || a.name == "__closure")
        {
            return Err(SHAPE);
        }
        let (mut vars, mut code) = (def_body.variables.clone(), def_body.code.clone());
        let was = code.clone();
        let mut found = None;
        let mut exits = Exits {
            found: &mut found,
            out: None,
            ops,
            depth,
        };
        self.answer_paths(&mut vars, &mut code, &mut exits)?;
        let link: LinkPath = found.ok_or(SHAPE)?;
        if was.any_node(&mut |n| matches!(n, Value::Set(v, _) if *v == link.param)) {
            return Err("a link into a parameter that is given another value");
        }
        Ok(link)
    }

    /// The path `d`, placed from its header, answers, as its file wrote it in `d@At`
    /// ([`Self::link_place`]); `None` where it has no one path.
    fn placed_link_path(&self, d: u32) -> Option<LinkPath> {
        let def = self.data.def(d);
        let at = self.data.source_nr(
            def.source,
            &crate::data::made_key(&format!("{}@At", def.name()), def.made),
        );
        let (code, _) = self.data.bodies_elsewhere.get(&at)?;
        let Value::Block(b) = code.unspan() else {
            return None;
        };
        let first = u16::try_from(def.attributes().len()).ok()?;
        let mut path = b.operators.first()?.clone();
        rename(&mut path, &|v| {
            Value::Var(if v < first { v } else { HOLE + (v - first) })
        });
        Some(LinkPath {
            param: path_root(self, &path)?,
            path,
            holes: (self.data.def(at).attributes()[usize::from(first)..].iter())
                .map(|a| a.typedef.clone())
                .collect(),
        })
    }

    /// For the callers in other files of the `-> &T` function `d`: its form `d@pl`
    /// ([`Self::link_form`]), and `d@At`, whose body is the place `d` answers with the positions
    /// and keys that form hands out as parameters.
    pub(super) fn make_link_forms(&mut self, d: u32, ops: Ops) {
        if !self.data.def(d).returned_ref {
            return;
        }
        if let Ok(link) = self.link_path(d, ops, 0)
            && self.link_form(d, &link, ops, 0).is_ok()
        {
            self.link_place(d, &link);
        }
    }

    fn link_place(&mut self, d: u32, link: &LinkPath) {
        let name = format!("{}@At", self.data.def(d).name());
        let at = self.data.add_ir_twin(
            d,
            crate::twins::Assumption::PlaceFollowed(link.param),
            &name,
            WHY,
        );
        let mut vars = Function::new(&name, "");
        for a in self.data.def(at).attributes() {
            let v = vars.add_unique("link", &a.typedef, u16::MAX);
            vars.become_argument(v);
        }
        let first = self.data.def(at).attributes().len();
        let def_body = &mut self.data.bodies[at as usize];
        def_body.code = Value::Null;
        def_body.variables = vars;
        for (i, tp) in (first..).zip(&link.holes) {
            crate::shared_call::insert_param(&mut self.data, at, i, tp);
        }
        let mut path = link.path.clone();
        rename(&mut path, &|v| {
            Value::Var(if v < HOLE { v } else { v - HOLE + first as u16 })
        });
        let result = self.data.def(at).returned.clone();
        self.data.bodies[at as usize].code = v_block(vec![path], result, "place follow");
    }

    /// `d@pl`: all that `d` does, its answer handed out as the positions and keys of `link`.
    fn link_form(&mut self, d: u32, link: &LinkPath, ops: Ops, depth: u8) -> Result<u32, Stopped> {
        let of = self.data.def(d);
        let name = format!("{}@pl", of.name());
        let known = self
            .data
            .source_nr(of.source, &crate::data::made_key(&name, of.made));
        if known != u32::MAX {
            return Ok(known);
        }
        let form = self.data.add_ir_twin(
            d,
            crate::twins::Assumption::PlaceFollowed(link.param),
            &name,
            WHY,
        );
        let first = self.data.def(form).attributes().len();
        let out: Vec<u16> = (first..)
            .zip(&link.holes)
            .map(|(at, tp)| {
                let by_ref = Type::RefVar(Box::new(tp.clone()));
                crate::shared_call::insert_param(&mut self.data, form, at, &by_ref)
            })
            .collect();
        let mut vars = self.data.body(form).variables.clone();
        let mut code = self.data.body(form).code.clone();
        let mut found = None;
        self.answer_paths(
            &mut vars,
            &mut code,
            &mut Exits {
                found: &mut found,
                out: Some(&out),
                ops,
                depth,
            },
        )?;
        let def = &mut self.data.definitions[form as usize];
        let def_body = &mut self.data.bodies[form as usize];
        def_body.variables = vars;
        def_body.code = code;
        def.returned = Type::Void;
        def.returned_ref = false;
        Ok(form)
    }

    /// Each exit of the body `code`, its answer read as a path and, for a form, handed out.
    fn answer_paths(
        &mut self,
        vars: &mut Function,
        code: &mut Value,
        x: &mut Exits,
    ) -> Result<(), Stopped> {
        self.written_returns(vars, code, x)?;
        self.answer_of(vars, code, x)
    }

    /// The exits a `return` makes.
    fn written_returns(
        &mut self,
        vars: &mut Function,
        v: &mut Value,
        x: &mut Exits,
    ) -> Result<(), Stopped> {
        if let Value::Return(answer) = v.unspan_mut() {
            let mut answer = std::mem::replace(&mut **answer, Value::Null);
            self.answer_of(vars, &mut answer, x)?;
            *v = Value::Insert(vec![answer, Value::Return(Box::new(Value::Null))]);
            return Ok(());
        }
        let mut out = Ok(());
        v.for_each_child_mut(&mut |c| {
            if out.is_ok() {
                out = self.written_returns(vars, c, x);
            }
        });
        out
    }

    /// The answer `v` as a path.
    fn answer_of(
        &mut self,
        vars: &mut Function,
        v: &mut Value,
        x: &mut Exits,
    ) -> Result<(), Stopped> {
        if unwrapped(v).is_none() {
            match v {
                Value::Span(b) => return self.answer_of(vars, &mut b.1, x),
                Value::Block(b) => {
                    b.result = Type::Void;
                    let last = b.operators.last_mut().ok_or(SHAPE)?;
                    return self.answer_of(vars, last, x);
                }
                Value::Insert(ops) => {
                    let last = ops.last_mut().ok_or(SHAPE)?;
                    return self.answer_of(vars, last, x);
                }
                Value::If(_, then, other) => {
                    self.answer_of(vars, then, x)?;
                    return self.answer_of(vars, other, x);
                }
                // Behind a `return` that was read already.
                Value::Return(_) => return Ok(()),
                _ => {}
            }
        }
        let mut place = std::mem::replace(v, Value::Null);
        let mut front = Vec::new();
        self.past_link_call(vars, &mut place, Some(&mut front), x.ops, x.depth + 1)?;
        let body = Body::default();
        self.settle(
            vars,
            &mut place,
            true,
            &mut front,
            &mut Vec::new(),
            &body,
            x.ops,
        )?;
        let param = path_root(self, &place).ok_or(SHAPE)?;
        if !vars.is_argument(param) {
            return Err("a link below a name of its own");
        }
        without_spans(&mut place);
        let (mut held, mut holes) = (Vec::new(), Vec::new());
        place.map_nodes(&mut |n| {
            if let Value::Var(v) = n
                && *v != param
            {
                held.push(*v);
                *n = Value::Var(HOLE + u16::try_from(held.len() - 1).unwrap_or(0));
            }
        });
        for h in &held {
            let tp = match vars.tp(*h).base() {
                Type::RefVar(inner) => inner.base().clone(),
                tp => tp.clone(),
            };
            if !crate::data::is_scalar(&tp) || holes.len() == 16 {
                return Err("a key that is no number");
            }
            holes.push(tp);
        }
        let link = LinkPath {
            param,
            path: place,
            holes,
        };
        match x.found {
            None => *x.found = Some(link),
            Some(old) if *old == link => {}
            Some(_) => return Err("a link to one of several places"),
        }
        if let Some(out) = x.out {
            front.extend(held.iter().zip(out).map(|(h, o)| v_set(*o, Value::Var(*h))));
        }
        *v = v_block(front, Type::Void, "place follow");
        Ok(())
    }
}
