// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-R-LentAnswer`, the clause of the parts — a function that builds its answer of places
//! inside its argument hands up a list of links to them where the caller only reads the answer
//! (loft#3171).
//!
//! `fn children(n: N) -> vector<N> { match n { Bin { l, r } => [l, r], … } }` has no list in its
//! argument to hand up: the list is new, and each element a copy of a part of `n`.  Such a call
//! names the body `f@lp<mask>`, whose lists hold where each part lies (`LentPart`) in place of a
//! copy of it, and the caller's reads of an element follow the link.
//!
//! Every element of every list the body answers is a place in a parameter: one value made in the
//! body keeps the copies of them all, for a list holds elements of one kind.  A place that may
//! be absent keeps them too: a copy of it is a record, and a link to it is none.
//!
//! What the callee may write, and what may happen in the caller while the answer is read, is
//! asked by [`crate::lent_answer`], whose proof this is.

use std::collections::{HashMap, HashSet};

use crate::data::{Block, Data, Deps, Type, Value};
use crate::database::{Parts as Shape, Stores};
use crate::lent_answer::{Exits, home_of, var_of};
use crate::variables::Function;

/// The size of a link in a list, what `OpSetDbRef` writes.
const LINK: i32 = 12;

/// The standard library's record of one link, and the lists of it.
#[derive(Clone, Copy)]
pub(crate) struct LinkTypes {
    def: u32,
    record: i32,
    list: i32,
    main: i32,
}

impl LinkTypes {
    pub(crate) fn new(data: &Data, stores: &Stores) -> Option<Self> {
        let def = data.source_nr(crate::data::STD_SOURCE, "LentPart");
        if def == u32::MAX {
            return None;
        }
        let elem = Type::Reference(def, Deps::none());
        let main = data.owned_vector_type(&elem, 0);
        let list = match &stores.types.get(usize::from(main))?.parts {
            Shape::Struct(fields) => fields.first()?.content,
            _ => return None,
        };
        Some(LinkTypes {
            def,
            record: i32::from(data.def(def).known_type()),
            list: i32::from(list),
            main: i32::from(main),
        })
    }

    fn element(&self, deps: &Deps) -> Type {
        Type::Reference(self.def, deps.clone())
    }

    /// The type of a list of links that borrows what `tp` borrows.
    pub(crate) fn list_like(&self, tp: &Type) -> Type {
        let deps = tp.deps_ref().cloned().unwrap_or_default();
        Type::Vector(Box::new(self.element(&Deps::none())), deps)
    }
}

/// Rewrites a body whose answer is built of places in its parameters.
pub(crate) struct Parts<'a> {
    e: &'a Exits<'a>,
    links: LinkTypes,
    /// The list is one of records that lie apart, whose elements are read through a word.
    linked: bool,
    /// The size of an element that lies in the list.
    size: i32,
    /// The answer's buffer and every list that is appended to one of these.
    lists: HashSet<u16>,
    /// The binds of the body's locals.
    binds: HashMap<u16, Vec<&'a Value>>,
    /// The stores made for those lists; the buffer is one where the body builds its list there.
    stores: HashSet<u16>,
    /// The locals that name the element being made.
    elements: HashSet<u16>,
    /// The locals of the body whose every bind is a place that is there.
    present: HashSet<u16>,
    /// The locals that hold a copy of a place on its way to an element, each with its place, and
    /// the locals those copies are made in.
    lifted: HashMap<u16, Value>,
    lifts: HashSet<u16>,
    mask: Vec<usize>,
    built: usize,
    made: Vec<(&'static str, Type, u16)>,
    /// The number the next local made gets, and the last scope of the body.
    next_var: u16,
    scope: u16,
}

const OTHER: &str = "the body uses the list it answers other than by building it";
const KEEPS_ONE: &str = "an element of the answer is no place that is there";

/// A body rewritten to answer links, and what its locals hold in it.
pub(crate) struct Linked {
    pub(crate) code: Value,
    /// The parameters the links lie in.
    pub(crate) mask: Vec<usize>,
    retyped: Vec<(u16, Type)>,
    /// The locals the walks over the lists handed over need, in the order they are numbered.
    made: Vec<(&'static str, Type, u16)>,
}

impl<'a> Parts<'a> {
    /// The body of `f` with every list it answers holding links, or why it keeps its copies.
    pub(crate) fn linked(
        e: &'a Exits<'a>,
        f: u32,
        stores: &Stores,
        links: LinkTypes,
    ) -> Result<Linked, &'static str> {
        let data = e.data;
        let body = data.body(f);
        let code = body.code();
        let element = crate::lent_answer::element_of(data.def(f).returned())
            .map(|d| data.def(d).known_type())
            .ok_or("the answer is no list of records")?;
        let mut p = Parts {
            e,
            links,
            linked: stores.is_linked(element),
            size: i32::from(stores.size(element)),
            lists: HashSet::from([e.buf]),
            binds: HashMap::new(),
            stores: HashSet::new(),
            elements: HashSet::new(),
            present: HashSet::new(),
            lifted: HashMap::new(),
            lifts: HashSet::new(),
            mask: Vec::new(),
            built: 0,
            made: Vec::new(),
            next_var: body.variables().count(),
            scope: last_scope(code),
        };
        code.walk(&mut |n| {
            if let Value::Set(x, rhs) = n
                && !matches!(rhs.unspan(), Value::Null)
            {
                p.binds.entry(*x).or_default().push(rhs);
            }
        });
        p.find_lists(code, body.variables());
        p.find_present(body.variables());
        p.find_lifts(code);
        let mut out = code.clone();
        p.link(&mut out, true)?;
        if p.built == 0 {
            return Err("no exit answers a list of places in a parameter");
        }
        p.mask.sort_unstable();
        let vars = body.variables();
        let mut retyped: Vec<(u16, Type)> = Vec::new();
        for &l in &p.lists {
            retyped.push((l, links.list_like(vars.tp(l))));
        }
        for &x in &p.elements {
            let deps = vars.tp(x).deps_ref().cloned().unwrap_or_default();
            retyped.push((x, links.element(&deps)));
        }
        let main = data.def_nr(&data.vector_wrapper_name(&links.element(&Deps::none())));
        for &s in p.stores.iter().filter(|s| **s != e.buf) {
            let deps = vars.tp(s).deps_ref().cloned().unwrap_or_default();
            retyped.push((s, Type::Reference(main, deps)));
        }
        Ok(Linked {
            code: out,
            mask: p.mask,
            retyped,
            made: p.made,
        })
    }

    /// The buffer, and every list appended to one of these that is no place itself; the stores
    /// made for them and the locals that name an element of one.
    fn find_lists(&mut self, code: &Value, vars: &Function) {
        loop {
            let before = self.lists.len();
            code.walk(&mut |n| {
                let (to, from) = match n {
                    Value::Call(op, args) if self.appends(*op) => {
                        (var_of(&args[0]), last_local(&args[1]))
                    }
                    Value::Set(to, rhs) => (Some(*to), var_of(rhs)),
                    // The list a body answers that it built in the buffer's own store.
                    Value::Return(_) | Value::Block(_) => (Some(self.e.buf), last_local(n)),
                    _ => return,
                };
                if let (Some(to), Some(from)) = (to, from)
                    && self.lists.contains(&to)
                    && !self.e.homes.contains_key(&from)
                    && !vars.is_argument(from)
                    && (!matches!(n, Value::Return(_) | Value::Block(_)) || self.in_buffer(from))
                {
                    self.lists.insert(from);
                }
            });
            if self.lists.len() == before {
                break;
            }
        }
        for (x, all) in &self.binds {
            for rhs in all {
                if let Value::Call(op, args) = rhs.unspan()
                    && let Some(of) = args.first().and_then(var_of)
                {
                    match self.e.data.def(*op).name() {
                        "OpGetField" if self.lists.contains(x) => {
                            self.stores.insert(of);
                        }
                        // The name the body keeps for the store of its buffer.
                        "OpRefAlias" if of == self.e.buf => {
                            self.stores.insert(*x);
                        }
                        "OpNewRecord" if self.lists.contains(&of) => {
                            self.elements.insert(*x);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// Is `x` the list in the store of the buffer, whatever its bind?
    fn in_buffer(&self, x: u16) -> bool {
        self.binds.get(&x).is_some_and(|all| {
            all.iter().all(|v| {
                matches!(v.unspan(), Value::Call(op, args)
                    if self.e.data.def(*op).name() == "OpGetField"
                        && var_of(&args[0]) == Some(self.e.buf))
            })
        })
    }

    fn appends(&self, op: u32) -> bool {
        op == self.e.append || op == self.e.replace
    }

    /// The locals whose every bind is a place that is there.
    fn find_present(&mut self, vars: &Function) {
        for &x in self.e.homes.keys() {
            if !self.binds.contains_key(&x) && !vars.tp(x).is_optional() {
                self.present.insert(x);
            }
        }
        loop {
            let more: Vec<u16> = self
                .binds
                .iter()
                .filter(|(x, all)| {
                    !self.present.contains(x)
                        && self.e.homes.contains_key(x)
                        && !vars.tp(**x).is_optional()
                        && all.iter().all(|v| self.is_there(v))
                })
                .map(|(x, _)| *x)
                .collect();
            if more.is_empty() {
                return;
            }
            self.present.extend(more);
        }
    }

    /// Is `v` a place that is there, for a parameter that is?  An element read by its index may
    /// lie past the end, except the one a walk stands on.
    fn is_there(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Var(x) => self.present.contains(x),
            Value::Call(op, args) => {
                let name = self.e.data.def(*op).name();
                matches!(name, "OpGetField" | "OpRefFromChildRec")
                    && args.first().is_some_and(|a| self.is_there(a))
            }
            // The step of a walk, which ends before the element past the last is used.
            Value::Block(b) if b.name == "iter next" => {
                b.operators.last().is_some_and(|l| self.steps(l))
            }
            _ => false,
        }
    }

    /// The element a walk reads: at once, or the field at its start where the list holds more
    /// beside it.
    fn steps(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Call(op, args) => match self.e.data.def(*op).name() {
                "OpGetVectorNullable" | "OpVectorRefNullable" => {
                    args.first().is_some_and(|a| self.is_there(a))
                }
                "OpGetField" => args.first().is_some_and(|a| self.steps(a)),
                _ => false,
            },
            _ => false,
        }
    }

    /// The one bind of the local `v` names.
    fn only_bind(&self, v: &Value) -> Option<&'a Value> {
        match self.binds.get(&var_of(v)?)?.as_slice() {
            [one] => Some(one.unspan()),
            _ => None,
        }
    }

    /// The parameters `v` is a place in.
    fn part(&mut self, v: &Value) -> Result<(), &'static str> {
        let mut from = Vec::new();
        if !home_of(v, self.e.data, &self.e.homes, &mut from) {
            return Err(KEEPS_ONE);
        }
        for p in from {
            if !self.mask.contains(&p) {
                self.mask.push(p);
            }
        }
        Ok(())
    }

    /// The copies a comprehension makes ahead of its element, `x = { lift = <place>; lift }`,
    /// where nothing reads either but the copy into the element.
    fn find_lifts(&mut self, code: &Value) {
        let data = self.e.data;
        let mut mentions: HashMap<u16, isize> = HashMap::new();
        let mut copied: HashSet<u16> = HashSet::new();
        code.walk(&mut |n| match n {
            Value::Var(x) => *mentions.entry(*x).or_default() += 1,
            Value::Call(op, args) => {
                let name = data.def(*op).name();
                if name == "OpFreeRef"
                    && let Some(x) = var_of(&args[0])
                {
                    *mentions.entry(x).or_default() -= 1;
                } else if name == "OpCopyRecord"
                    && self.element_of_list(&args[1]).is_some()
                    && let Some(x) = var_of(&args[0])
                {
                    copied.insert(x);
                }
            }
            _ => {}
        });
        let once = |x: &u16| mentions.get(x) == Some(&1);
        for &x in copied.iter().filter(|x| once(x)) {
            let Some(Value::Block(b)) = self.only_bind(&Value::Var(x)) else {
                continue;
            };
            let steps: Vec<&Value> = statements(b);
            if let [Value::Set(lift, place), Value::Var(answer)] = steps.as_slice()
                && lift == answer
                && once(lift)
                && self.only_bind(&Value::Var(*lift)).is_some()
                && self.is_there(place)
            {
                self.lifted.insert(x, (**place).clone());
                self.lifts.insert(*lift);
            }
        }
    }

    fn tracks(&self, x: u16) -> bool {
        self.lists.contains(&x) || self.stores.contains(&x) || self.elements.contains(&x)
    }

    fn is_list(&self, v: Option<&Value>) -> bool {
        v.and_then(var_of).is_some_and(|x| self.lists.contains(&x))
    }

    /// Every mention of an answered list in `n` spelled for a list of links.  `answers`: the
    /// value of `n` is the function's answer.
    fn link(&mut self, n: &mut Value, answers: bool) -> Result<(), &'static str> {
        if matches!(n.unspan(), Value::Set(x, _) if self.lifted.contains_key(x)) {
            *n = Value::Null;
            return Ok(());
        }
        match n.unspan_mut() {
            Value::Var(x) if self.tracks(*x) => {
                if answers && (*x == self.e.buf || self.in_buffer(*x)) {
                    Ok(())
                } else {
                    Err(OTHER)
                }
            }
            Value::Set(x, rhs) if self.tracks(*x) => {
                let list = self.lists.contains(x);
                match rhs.unspan_mut() {
                    Value::Null => Ok(()),
                    Value::Var(y) if list && self.lists.contains(y) => Ok(()),
                    // The buffer's store by its other name.
                    Value::Call(op, _) if !list && self.e.data.def(*op).name() == "OpRefAlias" => {
                        Ok(())
                    }
                    Value::Call(op, args) => {
                        let of = args.first().and_then(var_of).ok_or(OTHER)?;
                        match self.e.data.def(*op).name() {
                            "OpGetField" if list && self.stores.contains(&of) => {}
                            "OpNewRecord"
                                if self.elements.contains(x) && self.lists.contains(&of) => {}
                            _ => return Err(OTHER),
                        }
                        let at = if list { 2 } else { 1 };
                        args[at] = Value::Int(self.links.list);
                        Ok(())
                    }
                    _ => Err(OTHER),
                }
            }
            Value::Call(op, args) => {
                let op = *op;
                if let Some(whole) = self.link_call(op, args)? {
                    *n = whole;
                }
                Ok(())
            }
            Value::Return(inner) | Value::Drop(inner) => self.link(inner, true),
            Value::If(c, t, f) => {
                self.link(c, false)?;
                self.link(t, answers)?;
                self.link(f, answers)
            }
            Value::Block(b) => {
                if answers && matches!(b.result.base(), Type::Vector(..)) {
                    b.result = self.links.list_like(&b.result);
                }
                self.link_each(&mut b.operators, answers)
            }
            Value::Insert(items) => self.link_each(items, answers),
            Value::TupleGet(x, _) | Value::CallRef(x, _) if self.tracks(*x) => Err(OTHER),
            other => {
                let mut all = Ok(());
                other.for_each_child_mut(&mut |c| {
                    if all.is_ok() {
                        all = self.link(c, false);
                    }
                });
                all
            }
        }
    }

    fn link_each(&mut self, ops: &mut [Value], answers: bool) -> Result<(), &'static str> {
        let n = ops.len();
        for (i, o) in ops.iter_mut().enumerate() {
            // A value that nothing reads: an arm of a body that answers its buffer after it.
            let dropped = matches!(o.unspan(), Value::If(..) | Value::Block(_));
            self.link(o, answers && i + 1 == n || dropped)?;
        }
        Ok(())
    }

    /// An operation on an answered list, its store or its element; one that takes the place of
    /// the call is answered.
    fn link_call(&mut self, op: u32, args: &mut [Value]) -> Result<Option<Value>, &'static str> {
        let data = self.e.data;
        let name = data.def(op).name();
        let first = args.first().and_then(var_of);
        let list = self.is_list(args.first());
        let store = first.is_some_and(|x| self.stores.contains(&x));
        match name {
            "OpDatabase" if store => args[1] = Value::Int(self.links.main),
            "OpSetInt4" if store => return self.link_rest(&mut args[1..]),
            _ if name.starts_with("OpFree") && (store || list) => {}
            "OpFreeRef" if first.is_some_and(|x| self.lifts.contains(&x)) => {
                return Ok(Some(Value::Null));
            }
            "OpPreAllocVector" if list => args[2] = Value::Int(LINK),
            "OpClearVector" | "OpLengthVector" if list => {}
            _ if self.appends(op) && list => {
                if last_local(&args[1]).is_some_and(|x| self.lists.contains(&x)) {
                    if let Value::Block(b) = args[1].unspan_mut() {
                        b.result = self.links.list_like(&b.result);
                        let answer = b.operators.len() - 1;
                        self.link_each(&mut b.operators[..answer], false)?;
                    }
                    args[2] = Value::Int(self.links.record);
                } else {
                    // A list whose holder is absent reads as empty, as its copy was.
                    let place = args[1].clone();
                    self.part(&place)?;
                    let to = first.expect("a list is a local");
                    return Ok(Some(self.link_every(to, &place, op == self.e.replace)));
                }
            }
            "OpFinishRecord" if list => args[2] = Value::Int(self.links.list),
            "OpCopyRecord" => {
                let Some(to) = args.get(1).and_then(|a| self.element_of_list(a)) else {
                    return self.link_rest(args);
                };
                // A copy that takes its source over has a value to take, not a place.
                if !matches!(args[2].unspan(), Value::Int(tp) if tp & 0x8000 == 0) {
                    return Err(KEEPS_ONE);
                }
                self.built += 1;
                let set = data.def_nr("OpSetDbRef");
                let lifted = var_of(&args[0]).and_then(|x| self.lifted.get(&x)).cloned();
                let src = lifted.unwrap_or_else(|| args[0].clone());
                if !self.is_there(&src) {
                    return Err(KEEPS_ONE);
                }
                self.part(&src)?;
                return Ok(Some(Value::Call(
                    set,
                    vec![Value::Var(to), Value::Int(0), src],
                )));
            }
            _ => return self.link_rest(args),
        }
        Ok(None)
    }

    fn link_rest(&mut self, args: &mut [Value]) -> Result<Option<Value>, &'static str> {
        for a in args {
            self.link(a, false)?;
        }
        Ok(None)
    }

    /// The local of the element a copy goes to, itself or its start.
    fn element_of_list(&self, to: &Value) -> Option<u16> {
        let of = match to.unspan() {
            Value::Call(op, args) if self.e.data.def(*op).name() == "OpGetField" => {
                if !matches!(args[1].unspan(), Value::Int(0)) {
                    return None;
                }
                var_of(&args[0])?
            }
            _ => var_of(to)?,
        };
        self.elements.contains(&of).then_some(of)
    }

    /// `to` with a link to each element of the list at `place`, in place of a copy of them.
    fn link_every(&mut self, to: u16, place: &Value, replaces: bool) -> Value {
        let data = self.e.data;
        let op = |name: &str, args: Vec<Value>| Value::Call(data.def_nr(name), args);
        let (outer, inner) = (self.scope + 1, self.scope + 2);
        self.scope = inner;
        let (at, element) = (self.next_var, self.next_var + 1);
        self.next_var += 2;
        self.made.push(("link_at", crate::data::I64.clone(), outer));
        let deps = Deps::frame(vec![to]);
        self.made
            .push(("link_elm", self.links.element(&deps), inner));
        let i = || Value::Var(at);
        let read = if self.linked {
            op("OpVectorRefNullable", vec![place.clone(), i()])
        } else {
            op(
                "OpGetVectorNullable",
                vec![place.clone(), Value::Int(self.size), i()],
            )
        };
        let length = op("OpLengthVector", vec![place.clone()]);
        let leave = Value::Block(Box::new(in_scope(vec![Value::Break(0)], "break", inner)));
        let list = Value::Int(self.links.list);
        let whole = Value::Int(i32::from(u16::MAX));
        let link = |n: &str, args| op(n, args);
        let walk = Value::Loop(Box::new(in_scope(
            vec![
                crate::data::v_if(link("OpLeInt", vec![length, i()]), leave, Value::Null),
                Value::Set(
                    element,
                    Box::new(link(
                        "OpNewRecord",
                        vec![Value::Var(to), list.clone(), whole.clone()],
                    )),
                ),
                link("OpSetDbRef", vec![Value::Var(element), Value::Int(0), read]),
                link(
                    "OpFinishRecord",
                    vec![Value::Var(to), Value::Var(element), list, whole],
                ),
                Value::Set(at, Box::new(link("OpAddInt", vec![i(), Value::Int(1)]))),
            ],
            "links of a list",
            inner,
        )));
        let mut ops = Vec::new();
        if replaces {
            ops.push(link("OpClearVector", vec![Value::Var(to)]));
        }
        ops.extend([Value::Set(at, Box::new(Value::Int(0))), walk]);
        Value::Block(Box::new(in_scope(ops, "links", outer)))
    }
}

/// Statements that answer nothing, in scope `scope`.
fn in_scope(operators: Vec<Value>, name: &'static str, scope: u16) -> Block {
    Block {
        name,
        operators,
        result: Type::Void,
        scope,
        var_size: 0,
    }
}

/// The statements of `b` without the marks of a line.
fn statements(b: &Block) -> Vec<&Value> {
    let ops = b.operators.iter().map(Value::unspan);
    ops.filter(|o| !matches!(o, Value::Line(_))).collect()
}

/// The local `v` answers: itself, or the last of a block's.
fn last_local(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Block(b) => var_of(b.operators.last()?),
        Value::Return(inner) => last_local(inner),
        other => var_of(other),
    }
}

/// The highest scope number of `code`.
fn last_scope(code: &Value) -> u16 {
    let mut last = 1;
    code.walk(&mut |n| {
        if let Value::Block(b) | Value::Loop(b) = n
            && b.scope != u16::MAX
        {
            last = last.max(b.scope);
        }
    });
    last
}

impl Linked {
    /// Give the locals of `vars` the types they have in this body, and it the ones it needs more.
    pub(crate) fn declare(&self, vars: &mut Function) {
        for (x, tp) in &self.retyped {
            vars.set_type(*x, tp.clone());
        }
        for (name, tp, scope) in &self.made {
            vars.add_unique(name, tp, *scope);
        }
    }
}

/// The lists of the caller that are the answer `v` itself, when it reads no more of them than
/// their length and their elements.
pub(crate) fn lists_read(
    code: &Value,
    data: &Data,
    vars: &Function,
    v: u16,
    views: &HashSet<u16>,
) -> Result<HashSet<u16>, &'static str> {
    let lists: HashSet<u16> = views
        .iter()
        .copied()
        .filter(|&x| {
            x == v || {
                let mut same = false;
                code.walk(&mut |n| {
                    same |= matches!(n, Value::Set(y, rhs) if *y == x
                        && var_of(rhs).is_some_and(|r| views.contains(&r)
                            && matches!(vars.tp(r).base(), Type::Vector(..))));
                });
                same && matches!(vars.tp(x).base(), Type::Vector(..))
            }
        })
        .collect();
    fn read(n: &Value, data: &Data, lists: &HashSet<u16>) -> bool {
        let mut ok = true;
        match n.unspan() {
            Value::Var(x) => return !lists.contains(x),
            Value::Set(x, rhs) if lists.contains(x) && var_of(rhs).is_some() => return true,
            Value::Call(op, args) => {
                let own = matches!(data.def(*op).name(), "OpLengthVector" | "t_6vector_len")
                    || element_read(data, *op).is_some();
                if own && args.first().and_then(var_of).is_some() {
                    return args[1..].iter().all(|a| read(a, data, lists));
                }
            }
            _ => {}
        }
        n.unspan()
            .for_each_child(&mut |c| ok = ok && read(c, data, lists));
        ok
    }
    if read(code, data, &lists) {
        Ok(lists)
    } else {
        Err("the answer is used other than by its length and its elements")
    }
}

/// Where the index stands in a read of one element of a list, and the operation that reads one
/// by its size.
fn element_read(data: &Data, op: u32) -> Option<(usize, &'static str)> {
    match data.def(op).name() {
        "OpVectorRefNullable" => Some((1, "OpGetVectorNullable")),
        "OpVectorRef" => Some((1, "OpGetVector")),
        "OpGetVectorNullable" => Some((2, "OpGetVectorNullable")),
        "OpGetVector" => Some((2, "OpGetVector")),
        _ => None,
    }
}

/// Every read of an element of `lists` in `n` follows the link it finds there.
pub(crate) fn follow(n: &mut Value, data: &Data, lists: &HashSet<u16>) {
    if let Value::Call(op, args) = n
        && let Some((at, by_size)) = element_read(data, *op)
        && args
            .first()
            .and_then(var_of)
            .is_some_and(|x| lists.contains(&x))
    {
        let mut index = args[at].clone();
        follow(&mut index, data, lists);
        let read = Value::Call(
            data.def_nr(by_size),
            vec![args[0].clone(), Value::Int(LINK), index],
        );
        *n = Value::Call(data.def_nr("OpGetDbRef"), vec![read, Value::Int(0)]);
        return;
    }
    n.for_each_child_mut(&mut |c| follow(c, data, lists));
}
