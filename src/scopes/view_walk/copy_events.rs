// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-B-Copy`, `@FR-I-Write` — which plain binds a write reaches, whatever name it goes
//! through.  A plain bind kept as a view of its place (`c = o.a`, `@FR-B-View`) takes its copy
//! where something writes that place while the bind is in use, and the program can write one
//! place by many names: a link (`l = &o.a.n; l = 9`), a loop's variable (`for x in o.items {
//! x.n = 9 }`), another parameter that is the same record or holds it (`@FR-F-ParamHeap`), a
//! closure or a generator that was handed the record, the consumer of a generator between two
//! steps (`@FR-G-Arg-Share`).  [`Names`] is the one table that follows a name to the places it
//! may stand for; [`ViewWalk::reached_binds`] asks it for a write, and
//! [`ViewWalk::shake_written_by_calls`] and [`ViewWalk::shake_at_yield`] for what a call or a
//! `yield` lets run.
//!
//! Every fallback here errs toward *reached*, which costs a copy and never an answer.
use super::{ViewCause, ViewWalk, overlaps, plain_bind, record_cause};
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::scopes::disturbance::grown_containers;
use crate::scopes::places::{add_offset, named_place_depth, value_view_places_depth};
use crate::use_analysis::ANY_FIELD;
use crate::variables::Function;

/// One place a name may stand for: the variable and offset, the element reads between them, the
/// literal index of the element read nearest the variable.  `exact` is false where only the
/// variable is known (a type's dependency, a call's answer).
#[derive(Clone, Copy, Debug)]
pub(super) struct Named {
    var: u16,
    field: u32,
    depth: u8,
    index: Option<(u32, i32)>,
    exact: bool,
}

impl Named {
    /// Anywhere in `var`.
    fn whole(var: u16) -> Named {
        Named {
            var,
            field: ANY_FIELD,
            depth: 0,
            index: None,
            exact: false,
        }
    }
}

/// A [`Named`] place with the names it was reached through, the first one the spelling's own.
type Reached = (Named, Vec<u16>);

/// What each name of one function stands for.  Read once over the whole body, whatever path is
/// taken: a name bound twice stands for either place.
#[derive(Default)]
pub(super) struct Names {
    of: HashMap<u16, Vec<Named>>,
    /// The author's plain binds: a write through one goes to its copy, so a write is not
    /// followed past it, while what it views is.
    plain: HashSet<u16>,
    /// The names bound more than once, or to a place inside themselves.
    moving: HashSet<u16>,
    /// For each name that is no plain bind, the plain binds it stands for a place in: reading
    /// it reads them.
    parents: HashMap<u16, Vec<u16>>,
    /// The heap variables a function value or a generator this frame did not write may write:
    /// the parameters where one can be handed in, and what the frame handed to a call that can
    /// keep it in one.
    foreign: Vec<u16>,
    /// The heap parameters the program hands the frame.  A buffer the compiler adds is none: the
    /// caller made it for this call, so no name of the program reaches it (`@FR-F-Ret`).
    given: Vec<u16>,
}

/// The heap parameters of `function` a caller's program names.
fn given_params(function: &Function, data: &Data) -> Vec<u16> {
    let def = data.definitions.get(data.fn_def_nr(function) as usize);
    let lent = |v: u16| {
        function.label(v) != "__closure"
            && def.is_some_and(|d| {
                d.attributes()
                    .iter()
                    .any(|a| a.hidden && a.name == function.name(v))
            })
    };
    (0..function.count())
        .filter(|&v| function.is_argument(v) && names_a_heap(function.tp(v)) && !lent(v))
        .collect()
}

/// Does `tp` name a heap value or a place — anything a write can go through?
fn names_a_heap(tp: &Type) -> bool {
    matches!(tp.base(), Type::RefVar(_))
        || crate::data::holds_dbref(tp)
        || crate::parser::vectors::is_keyed(tp)
}

/// Can a value of `tp` hold a function value or a generator?  A `vector` of no named element, the
/// parameter of `len`, is asked for its size alone: what is in it has no type to be run as.
fn holds_code(data: &Data, tp: &Type) -> bool {
    !matches!(tp.base(), Type::Vector(of, _) if matches!(of.base(), Type::Unknown(_)))
        && crate::data::type_may_hold(data, tp, &[])
}

/// Can a caller hand the function `d` a function value or a generator, by itself or inside a
/// value?
fn takes_code(data: &Data, d: u32) -> bool {
    data.def(d)
        .attributes
        .iter()
        .any(|a| !a.hidden && holds_code(data, &a.typedef))
}

/// May the function `d` keep what it is handed in a function value or a generator — one it was
/// handed as well, or one it answers?
pub(crate) fn hands_to_code(data: &Data, d: u32) -> bool {
    holds_code(data, &data.def(d).returned) || takes_code(data, d)
}

/// `e` with the operators that only take a variable's link peeled off.
fn peel_link<'a>(e: &'a Value, data: &Data) -> &'a Value {
    match e.unspan() {
        Value::Call(d, args)
            if args.len() == 1
                && matches!(
                    data.def(*d).name(),
                    "OpVarRef" | "OpCreateStack" | "OpRefFromChildRec"
                ) =>
        {
            peel_link(&args[0], data)
        }
        other => other,
    }
}

impl Names {
    pub(super) fn of(code: &Value, function: &Function, data: &Data) -> Names {
        let mut names = Names::default();
        let mut sets: HashMap<u16, u32> = HashMap::default();
        let mut foreign: HashSet<u16> = HashSet::default();
        let mut keeps: HashMap<u32, bool> = HashMap::default();
        code.walk(&mut |n| match n {
            Value::Set(v, rhs) if !matches!(rhs.unspan(), Value::Null) => {
                names.bind(*v, rhs, function, data, &mut sets);
            }
            Value::Call(d, args) if !data.def(*d).name().starts_with("Op") => {
                if *keeps.entry(*d).or_insert_with(|| hands_to_code(data, *d)) {
                    for a in args {
                        foreign.extend(crate::use_analysis::arg_roots(data, a));
                    }
                }
            }
            Value::CallRef(f, args)
                if !matches!(function.tp(*f).base(), Type::Function(params, ret, ..)
                    if !holds_code(data, ret)
                        && !params.iter().any(|p| holds_code(data, p))) =>
            {
                for a in args {
                    foreign.extend(crate::use_analysis::arg_roots(data, a));
                }
            }
            _ => {}
        });
        names.given = given_params(function, data);
        if (0..function.count()).any(|p| {
            function.is_argument(p)
                && (function.label(p) == "__closure" || holds_code(data, function.tp(p)))
        }) {
            foreign.extend(&names.given);
        }
        foreign.retain(|&v| v < function.count() && names_a_heap(function.tp(v)));
        names.foreign = foreign.into_iter().collect();
        names.foreign.sort_unstable();
        for v in sets.into_iter().filter(|&(_, n)| n > 1).map(|(v, _)| v) {
            names.moving.insert(v);
        }
        let all: Vec<u16> = names.of.keys().copied().collect();
        for v in all {
            let up = names.vars_of(v, true);
            if up[1..].contains(&v) {
                names.moving.insert(v);
            }
            if !names.plain.contains(&v) {
                let held: Vec<u16> = names
                    .vars_of(v, false)
                    .into_iter()
                    .filter(|u| names.plain.contains(u))
                    .collect();
                if !held.is_empty() {
                    names.parents.insert(v, held);
                }
            }
        }
        names
    }

    fn bind(
        &mut self,
        v: u16,
        rhs: &Value,
        function: &Function,
        data: &Data,
        sets: &mut HashMap<u16, u32>,
    ) {
        if v >= function.count() || !names_a_heap(function.tp(v)) {
            return;
        }
        // A write through a link binds nothing.
        if matches!(function.tp(v).base(), Type::RefVar(_))
            && !super::link_set_repoints(data, function, v, rhs)
        {
            return;
        }
        *sets.entry(v).or_insert(0) += 1;
        if plain_bind(function, v, rhs) {
            self.plain.insert(v);
        }
        // An element just added is no place anything else names yet.
        if let Value::Call(d, _) = rhs.unspan()
            && matches!(
                data.def(*d).name(),
                "OpNewRecord" | "OpNewRecordNP" | "OpInsertVector" | "OpPlaceRecord"
            )
        {
            return;
        }
        let index = crate::use_analysis::root_element_index(data, rhs);
        let mut found: Vec<Named> = value_view_places_depth(rhs, data, function)
            .into_iter()
            .map(|((var, field), depth)| Named {
                var,
                field,
                depth,
                index,
                exact: true,
            })
            .collect();
        if found.is_empty()
            && let Value::Var(var) = peel_link(rhs, data)
            && *var != v
        {
            found.push(Named {
                var: *var,
                field: ANY_FIELD,
                depth: 0,
                index: None,
                exact: true,
            });
        }
        for d in function.tp(v).depend() {
            if d < function.count() && d != v && !found.iter().any(|n| n.var == d) {
                found.push(Named::whole(d));
            }
        }
        self.of.entry(v).or_default().extend(found);
    }

    /// `v` and every variable it may stand for a place in, itself first.  Past a plain bind
    /// only when `through_plain`.
    fn vars_of(&self, v: u16, through_plain: bool) -> Vec<u16> {
        let mut out = vec![v];
        let mut i = 0;
        while i < out.len() {
            let x = out[i];
            i += 1;
            if !through_plain && self.plain.contains(&x) {
                continue;
            }
            for n in self.of.get(&x).into_iter().flatten() {
                // Seen again, `v` is a name bound inside itself: kept once more, as the caller
                // that asks for it reads.
                if !out.contains(&n.var) {
                    out.push(n.var);
                } else if n.var == v && !out[1..].contains(&v) {
                    out.push(v);
                    return self.finish(out, through_plain);
                }
            }
        }
        out
    }

    /// The rest of [`Self::vars_of`] once `v` was met again.
    fn finish(&self, mut out: Vec<u16>, through_plain: bool) -> Vec<u16> {
        let mut i = 0;
        while i < out.len() {
            let x = out[i];
            i += 1;
            if !through_plain && self.plain.contains(&x) {
                continue;
            }
            for n in self.of.get(&x).into_iter().flatten() {
                if !out.contains(&n.var) {
                    out.push(n.var);
                }
            }
        }
        out
    }
}

/// What a write changes, as far as its spelling tells: the record or the vector it writes in,
/// and whether it changes a scalar of it only.
struct Changed {
    tp: Option<Type>,
    scalar: bool,
}

impl ViewWalk<'_> {
    fn names(&self) -> &Names {
        self.names
            .get_or_init(|| Names::of(self.code, self.function, self.data))
    }

    /// What `x` stands for at the statement being walked: where it is an open view the places
    /// it views now, else every place the body binds it to ([`Names`]).
    fn stands_for(&self, x: u16) -> Vec<Named> {
        let now: Vec<Named> = self
            .open
            .iter()
            .flatten()
            .filter(|(v, _, _)| *v == x)
            .map(|&(_, var, field)| Named {
                var,
                field,
                depth: self.view_depth.get(&x).copied().unwrap_or(0),
                index: self.view_index.get(&x).copied(),
                exact: true,
            })
            .collect();
        if now.is_empty() {
            self.names().of.get(&x).cloned().unwrap_or_default()
        } else {
            now
        }
    }

    /// The places `at` may stand for, itself first, each with the names passed on the way.
    /// Past a plain bind only when `through_plain`.
    fn places_of(&self, at: Named, through_plain: bool) -> Vec<Reached> {
        self.places_by(at, through_plain, |x| self.stands_for(x))
    }

    /// [`Self::places_of`], where `stands_for` says what a name stands for.
    fn places_by(
        &self,
        at: Named,
        through_plain: bool,
        stands_for: impl Fn(u16) -> Vec<Named>,
    ) -> Vec<Reached> {
        let mut out: Vec<Reached> = vec![(at, Vec::new())];
        let mut i = 0;
        while i < out.len() && out.len() < 64 {
            let (x, via) = out[i].clone();
            i += 1;
            if !through_plain && self.names().plain.contains(&x.var) {
                continue;
            }
            for n in stands_for(x.var) {
                if n.var == at.var || via.contains(&n.var) || n.var == x.var {
                    continue;
                }
                let mut path = via.clone();
                path.push(x.var);
                let next = Named {
                    var: n.var,
                    field: if n.depth == 0 {
                        add_offset(n.field, x.field)
                    } else {
                        n.field
                    },
                    depth: n.depth.saturating_add(x.depth),
                    index: if n.depth == 0 {
                        x.index.map(|(run, i)| (add_offset(n.field, run), i))
                    } else {
                        n.index
                    },
                    exact: n.exact && x.exact,
                };
                out.push((next, path));
            }
        }
        out
    }

    /// The plain binds `v` was read through, and where in each (`k = x.m[0]; y = k.v[0]`: `y`
    /// lies in `k`).  An open view names the root it resolves to, `x`; a write through a plain
    /// bind goes to that bind's own copy, which `v` views once there is one.
    fn plain_names_of(&self, v: u16) -> Vec<Reached> {
        let names = self.names();
        let itself = Named {
            var: v,
            field: 0,
            depth: 0,
            index: None,
            exact: true,
        };
        let mut through = self.places_by(itself, true, |x| {
            names.of.get(&x).cloned().unwrap_or_default()
        });
        through.retain(|(n, _)| n.var != v && names.plain.contains(&n.var));
        through
    }

    /// The variables of [`Self::places_of`].
    fn vars_at(&self, v: u16, through_plain: bool) -> Vec<u16> {
        self.places_of(Named::whole(v), through_plain)
            .into_iter()
            .map(|(n, _)| n.var)
            .collect()
    }

    /// The type of the record or collection the place expression `e` names, or `None` where the
    /// spelling does not tell.
    fn place_type(&self, e: &Value) -> Option<Type> {
        match peel_link(e, self.data) {
            Value::Var(v) => Some(self.function.tp(*v).peel_link().base().clone()),
            Value::Call(d, args) => match (self.data.def(*d).name(), args.as_slice()) {
                ("OpGetField", [base, off, ..]) => {
                    let Value::Int(off) = off.unspan() else {
                        return None;
                    };
                    self.field_type(&self.place_type(base)?, u32::try_from(*off).ok()?)
                }
                ("OpGetVector" | "OpGetVectorNullable", [base, ..]) => {
                    match self.place_type(base)?.base() {
                        // A scalar's slot is the vector's own: no value is held in it alone.
                        Type::Vector(e, _) if names_a_heap(e) => Some(e.base().clone()),
                        v @ Type::Vector(..) => Some(v.clone()),
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// The type of what lies at byte `off` of a value of type `tp`, itself for [`ANY_FIELD`].
    fn field_type(&self, tp: &Type, off: u32) -> Option<Type> {
        if off == ANY_FIELD {
            return Some(tp.clone());
        }
        let Type::Reference(rec, _) = tp.base() else {
            return None;
        };
        let known = usize::from(self.data.def(*rec).known_type());
        let crate::database::Parts::Struct(fields) = &self.database?.types.get(known)?.parts else {
            return None;
        };
        let f = fields.iter().find(|f| u32::from(f.position) == off)?;
        let a = self.data.attr(*rec, &f.name);
        (a != usize::MAX).then(|| self.data.attr_type(*rec, a).base().clone())
    }

    /// Is a value of `tp` a tag and the payload it decides on (a struct-enum, a slot that may be
    /// null)?  Its tag written, the payload beside it is another one or none.
    fn is_tagged(&self, tp: Option<&Type>) -> bool {
        match tp {
            Some(Type::Enum(_, payload, _)) => *payload,
            Some(Type::Reference(d, _)) => self.data.def_type(*d) != DefType::Struct,
            _ => false,
        }
    }

    /// Can the change `w` be seen in a value of `view`'s type?  Two places that share storage
    /// are one inside the other, so their types hold one another; a scalar of a record is seen
    /// only by what holds that record.
    fn shows(&self, view: u16, w: &Changed) -> bool {
        let Some(tp) = &w.tp else { return true };
        let v = self.function.tp(view).base();
        let holds =
            |a: &Type, b: &Type| crate::data::type_may_hold(self.data, a, std::slice::from_ref(b));
        // A struct-enum's tag decides which payload is there, and a record of one variant is
        // the enum's own record.
        let plain_record = match tp.base() {
            Type::Reference(d, _) => self.data.def_type(*d) == DefType::Struct,
            Type::Vector(..) => true,
            _ => false,
        };
        holds(v, tp) || !(w.scalar && plain_record) && holds(tp, v)
    }

    /// Do a write at `w` and a bind viewing `v` meet?  Asked at the first name the two share:
    /// two different fields of ONE name never overlap, so what that name itself stands for
    /// says nothing more — unless the name was moved between the two.
    fn meet(&self, w: &[Reached], v: &[Reached], span: u32, size: u32) -> bool {
        let apart = |a: &Named, b: &Named| {
            if !(a.exact && b.exact) {
                return false;
            }
            if matches!((a.index, b.index), (Some(one), Some(two)) if one.0 == two.0 && one.1 != two.1)
            {
                return true;
            }
            let (view, write) = match a.depth.cmp(&b.depth) {
                std::cmp::Ordering::Equal => (size, span),
                std::cmp::Ordering::Greater => (size, 1),
                std::cmp::Ordering::Less => (1, span),
            };
            !overlaps(b.field, view, a.field, write)
        };
        let mut settled: HashSet<u16> = HashSet::default();
        for (a, _) in w {
            for (b, _) in v {
                if a.var == b.var && apart(a, b) && !self.names().moving.contains(&a.var) {
                    settled.insert(a.var);
                }
            }
        }
        w.iter().any(|(a, a_via)| {
            v.iter().any(|(b, b_via)| {
                a.var == b.var
                    && !apart(a, b)
                    && !settled
                        .iter()
                        .any(|s| a_via.contains(s) && b_via.contains(s))
            })
        })
    }

    /// The open plain binds, each with the variable its view was opened on and where in it.
    fn open_plain_binds(&self) -> Vec<(u16, Named)> {
        self.open
            .iter()
            .flatten()
            .filter(|(v, _, _)| self.plain_binds.contains(v))
            .map(|&(v, var, field)| {
                let at = Named {
                    var,
                    field,
                    depth: self.view_depth.get(&v).copied().unwrap_or(0),
                    index: self.view_index.get(&v).copied(),
                    exact: true,
                };
                (v, at)
            })
            .collect()
    }

    /// The variables that may name storage of `v`'s through another parameter
    /// (`@FR-F-ParamHeap`): the parameters of an overlapping type, and for a closure's captures
    /// or a `&` scalar every heap parameter, since the type says nothing there.
    fn aliases_of(&self, v: u16) -> Vec<u16> {
        let given = &self.names().given;
        if !given.contains(&v) {
            return Vec::new();
        }
        let opaque = |p: u16| {
            self.function.label(p) == "__closure"
                || matches!(self.function.tp(p).base(), Type::RefVar(t) if !names_a_heap(t))
        };
        let mut out = self.param_aliases.get(&v).cloned().unwrap_or_default();
        for &p in given {
            if p != v && (opaque(v) || opaque(p)) && !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }

    /// The places the target `place` of a write spells, at `slot` in it.
    fn written_at(&self, place: &Value, slot: u32) -> Vec<Named> {
        let place = peel_link(place, self.data);
        if let Some(((var, field), depth)) = named_place_depth(place, self.data) {
            return vec![Named {
                var,
                field: if depth == 0 {
                    add_offset(field, slot)
                } else {
                    field
                },
                depth,
                index: crate::use_analysis::root_element_index(self.data, place),
                exact: true,
            }];
        }
        let captured = closure_of(self.function)
            .filter(|&cp| !crate::use_analysis::field_roots(self.data, place, cp).is_empty());
        crate::use_analysis::arg_roots(self.data, place)
            .into_iter()
            .chain(captured)
            .map(Named::whole)
            .collect()
    }

    /// The plain binds a write of `span` bytes at `n` reaches, whatever name it goes through
    /// (`@FR-I-Write`).
    fn reached_binds(&self, n: Named, span: u32, changed: &Changed) -> Vec<u16> {
        if !names_a_heap(self.function.tp(n.var)) {
            return Vec::new();
        }
        let write = self.places_of(n, false);
        let mut aliased: Vec<u16> = write
            .iter()
            .flat_map(|(w, _)| self.aliases_of(w.var))
            .collect();
        aliased.sort_unstable();
        aliased.dedup();
        let mut hit: Vec<u16> = Vec::new();
        for (v, view) in self.open_plain_binds() {
            if v == n.var || hit.contains(&v) {
                continue;
            }
            let mut views = self.places_of(view, true);
            views.extend(self.plain_names_of(v));
            if (views.iter().any(|(p, _)| aliased.contains(&p.var))
                || self.meet(&write, &views, span, self.view_size(v)))
                && self.shows(v, changed)
            {
                hit.push(v);
            }
        }
        hit
    }

    /// `@FR-B-Copy` — shake the plain binds the operators of `stmt` write, by whatever name:
    /// [`Self::track_write_backs`] asks the place itself, this the places its name stands for.
    /// `own` are the whole-record copies that put a binding back where it was taken from, which
    /// change nothing.
    pub(super) fn shake_written_by_name(&mut self, stmt: &Value, own: &[*const Value]) {
        if self.copy_rule.is_none() || self.plain_binds.is_empty() {
            return;
        }
        let mut writes: Vec<(Named, u32, Changed)> = Vec::new();
        stmt.walk(&mut |n| match n {
            Value::Call(d, args) => {
                let name = self.data.def(*d).name();
                if !name.starts_with("Op") || grows(name) || own.contains(&std::ptr::from_ref(n)) {
                    return;
                }
                let at = if crate::parser::op_writes_first_arg(name) {
                    args.first()
                } else if crate::parser::op_writes_second_arg(name) || name == "OpMoveField" {
                    args.get(1)
                } else {
                    None
                };
                let Some(target) = at else { return };
                let slot = match (name.starts_with("OpSet"), args.as_slice()) {
                    (true, [_, off, _, ..]) => match off.unspan() {
                        Value::Int(off) => u32::try_from(*off).ok(),
                        _ => None,
                    },
                    _ => None,
                };
                let tp = self.place_type(target);
                let whole = matches!(name, "OpCopyRecord" | "OpMoveField")
                    || name == "OpSetEnum" && slot == Some(0) && self.is_tagged(tp.as_ref());
                for at in self.written_at(target, slot.unwrap_or(ANY_FIELD)) {
                    writes.push((
                        at,
                        if whole { u32::MAX } else { 1 },
                        Changed {
                            tp: tp.clone(),
                            scalar: slot.is_some() && scalar_set(name),
                        },
                    ));
                }
            }
            Value::Set(v, rhs)
                if matches!(self.function.tp(*v).base(), Type::RefVar(_))
                    && !super::link_set_repoints(self.data, self.function, *v, rhs) =>
            {
                writes.push((
                    Named::whole(*v),
                    1,
                    Changed {
                        tp: self.place_type(&Value::Var(*v)),
                        scalar: false,
                    },
                ));
            }
            _ => {}
        });
        // A growth is named by the record and the field it grows, which only the walk of the
        // disturbances reads.  It changes the collection, never a value held in it.
        for (&(var, field), at) in &grown_containers(stmt, self.data, self.function, self.database)
        {
            let tp = (at.depth == 0)
                .then(|| self.field_type(self.function.tp(var).peel_link().base(), field))
                .flatten();
            writes.push((
                Named {
                    var,
                    field,
                    depth: at.depth,
                    index: at.index,
                    exact: true,
                },
                1,
                Changed { tp, scalar: true },
            ));
        }
        for (at, span, changed) in &writes {
            let hit = self.reached_binds(*at, *span, changed);
            self.shake_binds(&hit, at.var);
        }
    }

    /// `through` is the name the write went by, for `LOFT_TRACE_DISTURB=1`.
    fn shake_binds(&mut self, hit: &[u16], through: u16) {
        for &v in hit {
            if crate::env_once!(std::env::var_os("LOFT_TRACE_DISTURB").is_some()) {
                eprintln!(
                    "[copy-event] {} `{}` written through `{}` at line {}",
                    self.function.name,
                    self.function.name(v),
                    self.function.name(through),
                    self.line
                );
            }
            let container = self
                .open
                .iter()
                .flatten()
                .find(|(w, _, _)| *w == v)
                .map_or(v, |(_, c, _)| *c);
            let d = self.copy_disturbance(ViewCause::Written, container);
            record_cause(&mut self.shaken, v, d);
        }
    }

    /// [`runs_foreign_code`], where something this frame reads was handed to that code.
    pub(super) fn runs_foreign_code_here(&self, n: &Value) -> bool {
        runs_foreign_code(n, self.data) && !self.names().foreign.is_empty()
    }

    /// `@FR-B-Copy` — shake the plain binds whose place `stmt` writes by a CALL: a callee that
    /// writes through a parameter, a closure of this frame that writes what it captured, and a
    /// function value or a generator of another frame, which may write whatever was handed to
    /// that frame.  Coarse — any place of the variable — which costs at most a copy.
    pub(super) fn shake_written_by_calls(&mut self, stmt: &Value) {
        if self.copy_rule.is_none() || self.plain_binds.is_empty() {
            return;
        }
        let mut roots: HashSet<u16> = HashSet::default();
        stmt.walk(&mut |n| match n {
            Value::Call(d, _) if !self.data.def(*d).name().starts_with("Op") => {
                roots.extend(crate::use_analysis::written_through_locals(n, self.data));
            }
            Value::CallRef(..) => {
                roots.extend(crate::use_analysis::written_through_locals(n, self.data));
            }
            _ => {}
        });
        if let Some(cp) = closure_of(self.function)
            && stmt.any_node(&mut |n| crate::use_analysis::call_writes_a_capture(n, self.data, cp))
        {
            roots.insert(cp);
        }
        // What runs unseen may write any field of what it reaches, so no type spares a bind.
        let mut unseen: Vec<u16> = Vec::new();
        if !self.closure_written.is_empty()
            && stmt.any_node(&mut |n| self.call_reaches_a_closure(n))
        {
            unseen.extend(self.closure_written.iter().copied());
        }
        if stmt.any_node(&mut |n| self.runs_foreign_code_here(n)) {
            unseen.extend(self.names().foreign.iter().copied());
        }
        if self.releases_unseen(stmt) {
            unseen.extend(self.closure_written.iter().copied());
            unseen.extend(self.names().foreign.iter().copied());
        }
        self.shake_reached(&roots, &unseen);
    }

    /// `@FR-B-View`, `@FR-H-Drop` — does `stmt` bind a name whose value a drop hook releases, a
    /// hook that may run a function value (loft#3627)?  A new value releases the one before it,
    /// and the end of the block the last.  That end is no event of its own: it follows the bind,
    /// and a place bound between the two ends with the block too.
    ///
    /// Asked for every statement, so it reads the answer at hand and never the program: a look
    /// through all definitions here costs the square of the program's size.
    fn releases_unseen(&self, stmt: &Value) -> bool {
        stmt.any_node(&mut |n| {
            matches!(n, Value::Set(v, _)
            if crate::use_analysis::release_runs_unseen_code(
                self.data,
                self.function.tp(*v),
            ))
        }) && (!self.closure_written.is_empty() || !self.names().foreign.is_empty())
    }

    /// `@FR-G-Arg-Share` — a generator's arguments are its consumer's too, which may write them
    /// between two steps: every `yield` in `stmt` shakes the plain binds rooted at one.
    pub(super) fn shake_at_yield(&mut self) {
        if self.copy_rule.is_none() || self.plain_binds.is_empty() {
            return;
        }
        let mut handed = self.names().given.clone();
        handed.extend(self.names().foreign.iter().copied());
        self.shake_reached(&HashSet::default(), &handed);
    }

    /// Shake the plain binds that view a place of a variable `written` or `unseen` names, or of
    /// one its name stands for.  A bind handed over itself is written THROUGH, and has its copy.
    fn shake_reached(&mut self, written: &HashSet<u16>, unseen: &[u16]) {
        if written.is_empty() && unseen.is_empty() {
            return;
        }
        let mut hit: Vec<(u16, u16)> = Vec::new();
        for (v, view) in self.open_plain_binds() {
            if written.contains(&v) || hit.iter().any(|(h, _)| *h == v) {
                continue;
            }
            let mut views = self.vars_at(view.var, true);
            views.extend(self.plain_names_of(v).into_iter().map(|(n, _)| n.var));
            let by_name = |r: u16| {
                self.vars_at(r, false).iter().any(|w| {
                    views.contains(w) || self.aliases_of(*w).iter().any(|a| views.contains(a))
                })
            };
            let seen = |r: u16| {
                r == view.var
                    || by_name(r)
                        && self.shows(
                            v,
                            &Changed {
                                tp: Some(self.function.tp(r).peel_link().base().clone()),
                                scalar: false,
                            },
                        )
            };
            let through = written
                .iter()
                .find(|&&r| seen(r))
                .or_else(|| unseen.iter().find(|&&r| by_name(r)));
            if let Some(&r) = through {
                hit.push((v, r));
            }
        }
        for (v, r) in hit {
            self.shake_binds(&[v], r);
        }
    }

    /// The plain binds `used` stands for a place in: a loop over `c.xs`, a capture of a `match`
    /// on `c`, a link into `c` read `c` wherever they are read, so a write that reached `c`
    /// before that read gives `c` its copy.
    pub(super) fn plain_parents(&self, used: &[u16]) -> Vec<u16> {
        if self.copy_rule.is_none() || !self.plain_binds.iter().any(|v| self.shaken.contains_key(v))
        {
            return Vec::new();
        }
        used.iter()
            .filter_map(|u| self.names().parents.get(u))
            .flatten()
            .copied()
            .filter(|p| self.plain_binds.contains(p))
            .collect()
    }
}

/// What the frame writes through as a whole, for the one bind whose copy is decided apart from
/// the walk (`use_analysis::view_elision_bind`, a call's answer read as a view of its
/// argument): the locals written through by name, and with them every variable a link written
/// whole stands for, whatever a function value or a generator of another frame may write, and a
/// generator's own arguments, which its consumer writes between two steps
/// (`@FR-G-Arg-Share`), and what a closure built here writes of its captures.
pub(in crate::scopes) fn frame_writes(
    code: &Value,
    function: &Function,
    data: &Data,
) -> HashSet<u16> {
    let mut written = crate::use_analysis::written_through_locals(code, data);
    if !crate::keys::copy_rule() {
        return written;
    }
    // Most bodies have none of the three events: the names are read at the first one.
    let names = std::cell::OnceCell::new();
    let names = || names.get_or_init(|| Names::of(code, function, data));
    code.walk(&mut |n| match n {
        Value::Set(v, rhs)
            if matches!(function.tp(*v).base(), Type::RefVar(_))
                && !super::link_set_repoints(data, function, *v, rhs) =>
        {
            written.extend(names().vars_of(*v, false));
        }
        Value::Yield(_) => {
            written.extend(&names().given);
        }
        _ if runs_foreign_code(n, data) => written.extend(names().foreign.iter().copied()),
        _ => {}
    });
    written.extend(crate::use_analysis::closure_written_captures(code, data));
    // `@FR-B-View` — a link handed to a callee that writes it writes the place it was bound to,
    // which the type of one to a number or a text does not name.
    let links: Vec<u16> = written
        .iter()
        .copied()
        .filter(|&v| !function.is_argument(v) && matches!(function.tp(v).base(), Type::RefVar(_)))
        .collect();
    for v in links {
        written.extend(names().vars_of(v, false));
    }
    written
}

/// The record a lambda reads its captures out of.
pub(super) fn closure_of(function: &Function) -> Option<u16> {
    (0..function.count()).find(|&v| function.is_argument(v) && function.label(v) == "__closure")
}

/// `@FR-F-ParamHeap` — for each heap parameter the others that may name the same store
/// ([`crate::data::store_sharing_params`]).  A lambda's closure is one of them, a record it
/// captured being the caller's as an argument is; it follows the work buffers in the variable
/// table and not in the declaration, so it is numbered apart.
pub(super) fn param_aliases(function: &Function, data: &Data) -> HashMap<u16, Vec<u16>> {
    // Asked from the active file, so two parameters of a library's function are taken for two
    // stores (loft#3709): the whole-program answer refuses a `&` into one of them beside a call
    // that grows a list the other only holds.
    let d_nr = data.fn_def_nr_in_use(function);
    let closure = closure_of(function).and_then(|v| {
        let at = data
            .definitions
            .get(d_nr as usize)?
            .attributes
            .iter()
            .position(|a| a.label() == "__closure")?;
        Some((v, u16::try_from(at).ok()?))
    });
    let declared = |v: u16| match closure {
        Some((var, at)) if var == v => Some(at),
        Some((var, at)) if v >= at.min(var) => None,
        _ => Some(v),
    };
    // Two captures that may be one record stand in one variable: it is its own alias.
    let captures_share = |v: u16| {
        matches!(function.tp(v).base(), Type::Reference(rec, _)
            if crate::data::captures_may_share(data, *rec))
    };
    (0..function.count())
        .filter(|&v| function.is_argument(v))
        .filter_map(|v| {
            let others: Vec<u16> = crate::data::store_sharing_params(data, d_nr, declared(v)?)
                .into_iter()
                .map(|p| match closure {
                    Some((var, at)) if at == p => var,
                    _ => p,
                })
                .chain(
                    closure
                        .filter(|&(var, _)| var == v && captures_share(var))
                        .map(|(var, _)| var),
                )
                .collect();
            (!others.is_empty()).then_some((v, others))
        })
        .collect()
}

/// May the call `n` run a function value or step a generator another frame made?  One that hands
/// such a value to a function no body of which runs it does not.
fn runs_foreign_code(n: &Value, data: &Data) -> bool {
    match n.unspan() {
        Value::CallRef(..) => true,
        Value::Call(d, args) => {
            let name = data.def(*d).name();
            if name.starts_with("Op") {
                return name == "OpCoroutineNext";
            }
            (takes_code(data, *d)
                || args
                    .iter()
                    .any(|a| a.any_node(&mut |x| matches!(x, Value::FnRef(..)))))
                && crate::use_analysis::runs_unseen_code(data, *d)
        }
        _ => false,
    }
}

/// Does the operator `name` only add to a collection?  [`grown_containers`] names the place.
fn grows(name: &str) -> bool {
    name.starts_with("OpPush")
        || name.starts_with("OpNewRecord")
        || matches!(name, "OpFinishRecord" | "OpAppendVector" | "OpAppendCopy")
}

/// Does the field set `name` write a value that holds nothing: a number, a boolean, a
/// character, a text?  Any other set may put a record or a collection in the field.
fn scalar_set(name: &str) -> bool {
    [
        "OpSetInt",
        "OpSetByte",
        "OpSetShort",
        "OpSetFloat",
        "OpSetSingle",
        "OpSetBool",
        "OpSetCharacter",
        "OpSetText",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}
