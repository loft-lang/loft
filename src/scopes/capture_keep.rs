// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-P-Cap-View` — a pattern's capture answers the value it matched.  It is a view of the
//! subject's place, so a write through it reaches the subject; where the arm gives that place a
//! new value while the capture is read afterwards, the capture first moves to a copy of its own:
//!
//! ```text
//! match b { B { k } => { k.n = 9; b.k = mk(50); k.n } }
//!
//!   k.n = 9                                    // b.k is written
//!   __keep_capture_1 = k;  k = __keep_capture_1  // written here, in front of the new value
//!   b.k = mk(50)
//!   k.n                                        // 9
//! ```
//!
//! The view walk finds the statements ([`CaptureKeeps`], [`ViewWalk::capture_keeps`]): the ones
//! that end a capture a later statement reads.  An arm that gives the place no new value, or
//! reads the capture no more, gets nothing.
//!
//! A `text` payload's capture holds its characters already, and each write to it is written back
//! into the subject (`Function::text_payload_views`).  A write reached after the place got its
//! new value loses that write back; the ones in front of it keep theirs.  Where only some paths
//! gave the place its new value, the write back goes through a view of the text's slot, which
//! those paths point at a cell of its own ([`write_through_places`]).
use super::disturbance::{
    Disturbance, disturbance_site, disturbance_via, report_materialised_view,
};
use super::view_walk::ViewWalk;
use crate::data::{Data, DefType, Type, Value, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// The prefix of the local that holds a capture's copy.
const KEEP: &str = "__keep_capture_";

/// The prefix of the local that views the slot of a `text` capture.
const PLACE: &str = "__text_place_";

/// The record of one text a view of a slot is pointed at once the slot has another value.
pub(crate) const TEXT_CELL: &str = "__cell_text";

/// `LOFT_NO_CAPTURE_KEEP=1` leaves every capture a view of its place, copied at its bind where
/// the store under it is released.
pub(crate) fn enabled() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_CAPTURE_KEEP").is_some())
}

/// Is `v` a capture a new value of its place ends: one that views the place, or a `text` one whose
/// writes are written back into it?
pub(super) fn ends_with_its_place(function: &Function, v: u16) -> bool {
    views_a_place(function, v) || function.text_payload_views.contains(&v)
}

/// Does `code` give `v` a value in front of every read it makes of it, on every path?
pub(super) fn binds_before_reads(code: &Value, v: u16) -> bool {
    let mut early = false;
    let bound = bound_after(code, v, false, &mut early);
    !early && (bound.0 || bound.1 || code.any_node(&mut |n| binds(n, v)))
}

/// Does `node` give `v` a value?  Its `null` at a block's entry is none.
fn binds(node: &Value, v: u16) -> bool {
    matches!(node, Value::Set(x, value) if *x == v && !matches!(value.unspan(), Value::Null))
}

/// Is `v` bound after `node`, where it was `bound` before: on the paths `node` answers true, and
/// on those it answers false?  A pattern's test binds its captures and answers true, so the arm
/// has them and the arms after it do not; a path that leaves reaches neither.  `early` is set by
/// a read of `v` where it is not bound.  A form not named here evaluates its parts in order and
/// answers one thing on every path.
fn bound_after(node: &Value, v: u16, bound: bool, early: &mut bool) -> (bool, bool) {
    let both = |b: bool| (b, b);
    match node.unspan() {
        Value::Boolean(answer) => (bound || !answer, bound || *answer),
        Value::Var(x) | Value::TupleGet(x, _) | Value::FnRefDnr(x) => {
            *early |= *x == v && !bound;
            both(bound)
        }
        Value::Set(_, value) => {
            let (t, f) = bound_after(value, v, bound, early);
            both((t && f) || binds(node.unspan(), v))
        }
        Value::If(test, then, other) => {
            let (yes, no) = bound_after(test, v, bound, early);
            let t = bound_after(then, v, yes, early);
            let f = bound_after(other, v, no, early);
            (t.0 && f.0, t.1 && f.1)
        }
        Value::Block(b) => {
            let mut at = both(bound);
            for op in &b.operators {
                at = bound_after(op, v, at.0 && at.1, early);
            }
            at
        }
        Value::Insert(ops) => {
            let mut at = both(bound);
            for op in ops {
                at = bound_after(op, v, at.0 && at.1, early);
            }
            at
        }
        // A body that runs no time binds nothing.
        Value::Loop(b) => {
            let mut at = bound;
            for op in &b.operators {
                let (t, f) = bound_after(op, v, at, early);
                at = t && f;
            }
            both(bound)
        }
        Value::Return(value) => {
            bound_after(value, v, bound, early);
            both(true)
        }
        Value::Break(_) | Value::Continue(_) => both(true),
        other => {
            if let Value::CallRef(x, _) | Value::Iter(x, ..) | Value::FnRef(_, x, _) = other {
                *early |= *x == v && !bound;
            }
            let mut at = bound;
            other.for_each_child(&mut |child| {
                let (t, f) = bound_after(child, v, at, early);
                at = t && f;
            });
            both(at)
        }
    }
}

/// Is `v` a capture that views a heap place?  A scalar and a `text` one hold their value.
pub(super) fn views_a_place(function: &Function, v: u16) -> bool {
    function.is_capture(v)
        && matches!(
            function.tp(v).base(),
            Type::Reference(..)
                | Type::Enum(_, true, _)
                | Type::Vector(..)
                | Type::Hash(..)
                | Type::Index(..)
                | Type::Sorted(..)
                | Type::Radix(..)
                | Type::Trie(..)
        )
}

/// The captures of `code` that [`rewrite_program`] gave a copy: the scope pass leaves their
/// binds alone.
pub(super) fn kept(code: &Value, function: &Function) -> HashSet<u16> {
    let mut out = HashSet::default();
    if (0..function.count()).any(|v| function.label(v).starts_with(KEEP)) {
        code.walk(&mut |n| {
            let Value::Set(v, rhs) = n else { return };
            let place = match rhs.unspan() {
                Value::Call(_, args) => args.first().map_or(&**rhs, Value::unspan),
                other => other,
            };
            if let Value::Var(w) = place
                && function.label(*w).starts_with(KEEP)
            {
                out.insert(*v);
            }
        });
    }
    out
}

/// The capture whose value the variable `keep` holds ([`write_keeps`]); `None` for any other
/// variable.
pub(crate) fn kept_capture(
    code: &Value,
    function: &Function,
    data: &Data,
    keep: u16,
) -> Option<u16> {
    if !function.label(keep).starts_with(KEEP) {
        return None;
    }
    let mut capture = None;
    code.walk(&mut |n| {
        let source = match n {
            Value::Set(k, rhs) if *k == keep => rhs.unspan(),
            Value::Call(d, args) => match (data.def(*d).name(), args.as_slice()) {
                ("OpReplaceVector", [to, from, _]) | ("OpReplaceKeyed", [from, to, _])
                    if matches!(to.unspan(), Value::Var(k) if *k == keep) =>
                {
                    from.unspan()
                }
                _ => return,
            },
            _ => return,
        };
        if let Value::Var(v) = source {
            capture = Some(*v);
        }
    });
    capture
}

/// The statements of `code`, and all they hold, that run after `keep` got its value on every path.
pub(crate) fn after_keep(code: &Value, keep: u16) -> HashSet<*const Value> {
    let mut out = HashSet::default();
    after_keep_in(code, keep, false, &mut out);
    out
}

/// Whether `keep` has its value after `node`, given whether it has it before.
fn after_keep_in(node: &Value, keep: u16, mut held: bool, out: &mut HashSet<*const Value>) -> bool {
    if held {
        out.insert(std::ptr::from_ref(node));
    }
    match node {
        Value::Span(b) => after_keep_in(&b.1, keep, held, out),
        Value::Block(b) | Value::Loop(b) => {
            let before = held;
            for o in &b.operators {
                held = after_keep_in(o, keep, held, out);
            }
            if matches!(node, Value::Loop(_)) {
                before
            } else {
                held
            }
        }
        Value::Insert(ops) => {
            for o in ops {
                held = after_keep_in(o, keep, held, out);
            }
            held
        }
        Value::If(c, t, e) => {
            held = after_keep_in(c, keep, held, out);
            let then = after_keep_in(t, keep, held, out);
            let other = after_keep_in(e, keep, held, out);
            then && other
        }
        // The capture is bound to the value kept right after the copy.
        Value::Set(_, rhs) => {
            let named = match rhs.unspan() {
                Value::Call(_, args) => args.first().map(Value::unspan),
                other => Some(other),
            };
            held || matches!(named, Some(Value::Var(k)) if *k == keep)
        }
        _ => held,
    }
}

/// The statements that ended one capture on the paths to this point.
#[derive(Clone, Default)]
pub(super) struct Ended {
    at: Vec<*const Value>,
    /// Every path here passed one of them, so a later one ends nothing more.
    always: bool,
}

/// What the walk remembers of the captures' ends: the statement it is at, the ends per path,
/// and the ones a later read confirmed.
#[derive(Default)]
pub(super) struct CaptureKeeps {
    pub(super) at: *const Value,
    pub(super) ended: HashMap<u16, Ended>,
    pub(super) confirmed: Vec<(*const Value, u16)>,
    /// The statements that read a `text` capture where it may have ended: a write back among them
    /// is dropped.
    pub(super) past: Vec<*const Value>,
    /// The ends of a `text` capture that a later statement reads where not every path ended it.
    halves: Vec<(*const Value, u16)>,
    /// The appends spelled against the field a linked group's capture projects
    /// (`Function::group_write_views`), where the capture may have ended.
    pub(super) grouped: Vec<*const Value>,
    /// The statements that build a closure over a capture.
    built: HashMap<u16, Vec<*const Value>>,
    /// Where each bound name's place lies in the innermost record that holds it
    /// ([`ViewWalk::inner_offset`]).
    pub(super) inner: HashMap<u16, Option<u32>>,
    /// The captures used after they ended: what ended each, and whether something writes through
    /// it from there on.
    noted: Vec<(u16, Disturbance, bool)>,
}

impl CaptureKeeps {
    /// The statements that ended `v` on a path to this point.
    pub(super) fn enders(&self, v: u16) -> &[*const Value] {
        self.ended.get(&v).map_or(&[], |e| &e.at)
    }

    /// The statement the walk is at ends `v`.
    pub(super) fn end(&mut self, v: u16) {
        let e = self.ended.entry(v).or_default();
        if !e.always {
            if !e.at.contains(&self.at) {
                e.at.push(self.at);
            }
            e.always = true;
        }
    }

    /// The `text` capture `v` is read; answers whether it may have ended.
    pub(super) fn read_text(&mut self, v: u16) -> bool {
        let Some(e) = self.ended.get(&v).filter(|e| !e.at.is_empty()) else {
            return false;
        };
        self.past.push(self.at);
        if !e.always {
            for &at in &e.at {
                if !self.halves.contains(&(at, v)) {
                    self.halves.push((at, v));
                }
            }
        }
        true
    }

    /// `v` is read; answers whether it may have ended.
    pub(super) fn read(&mut self, v: u16) -> bool {
        let ends = self.ended.get(&v).map_or(&[][..], |e| &e.at);
        for &at in ends {
            if !self.confirmed.contains(&(at, v)) {
                self.confirmed.push((at, v));
            }
        }
        !ends.is_empty()
    }

    /// `v`, which `cause` ended, is used, and written through where `written`.
    pub(super) fn note(&mut self, v: u16, cause: Disturbance, written: bool) {
        match self.noted.iter_mut().find(|(c, _, _)| *c == v) {
            Some((_, _, w)) => *w |= written,
            None => self.noted.push((v, cause, written)),
        }
    }

    pub(super) fn is_noted(&self, v: u16) -> bool {
        self.noted.iter().any(|(c, _, _)| *c == v)
    }

    /// The ended captures among `roots` are written through.
    pub(super) fn written(&mut self, roots: &[u16]) {
        for (v, _, w) in &mut self.noted {
            *w |= roots.contains(v);
        }
    }

    /// `v`'s group is appended to through the field it projects, by `write`, where `v` may have
    /// ended: the append is `v`'s own from here on.  Where a path reaches it with the place as it
    /// was, the statement that makes the element (`opens`) copies `v` first: one append names one
    /// owner, so on that path the subject does not get the element.
    pub(super) fn append(&mut self, v: u16, write: *const Value, opens: bool) {
        let Some(e) = self.ended.get_mut(&v).filter(|e| !e.at.is_empty()) else {
            return;
        };
        if !self.grouped.contains(&write) {
            self.grouped.push(write);
        }
        if opens && !e.always {
            if !self.confirmed.contains(&(self.at, v)) {
                self.confirmed.push((self.at, v));
            }
            e.always = true;
        }
    }

    /// The statement the walk is at builds a closure over `v`.
    pub(super) fn build(&mut self, v: u16) {
        let built = self.built.entry(v).or_default();
        if !built.contains(&self.at) {
            built.push(self.at);
        }
    }

    /// `v` ended under a closure that holds it, which may read it at any time: the copy is made
    /// where the closure is built, so the two share one record.  Answers whether there is one.
    pub(super) fn read_by_closure(&mut self, v: u16) -> bool {
        let built = self.built.get(&v).map_or(&[][..], Vec::as_slice);
        for &at in built {
            if !self.confirmed.contains(&(at, v)) {
                self.confirmed.push((at, v));
            }
        }
        !built.is_empty()
    }

    /// Join the ends another path reaches this point with.
    pub(super) fn join(&mut self, other: HashMap<u16, Ended>) {
        for (v, e) in &mut self.ended {
            e.always &= other.get(v).is_some_and(|o| o.always);
        }
        for (v, o) in other {
            match self.ended.get_mut(&v) {
                Some(e) => {
                    for at in o.at {
                        if !e.at.contains(&at) {
                            e.at.push(at);
                        }
                    }
                }
                None => {
                    self.ended.insert(
                        v,
                        Ended {
                            at: o.at,
                            always: false,
                        },
                    );
                }
            }
        }
    }
}

/// Write the copies in front of the statements that need them, in every body not yet scoped.
pub(crate) fn rewrite_program(data: &mut Data, database: &mut crate::database::Stores) {
    if !enabled() {
        return;
    }
    let candidates: Vec<u32> = (0..data.definitions())
        .filter(|&d| {
            let def = data.def(d);
            let def_body = data.body(d);
            matches!(def.def_type, DefType::Function)
                && !def_body.variables.done
                && !matches!(def_body.code, Value::Null)
                && (0..def_body.variables.count())
                    .any(|v| ends_with_its_place(&def_body.variables, v))
        })
        .collect();
    if candidates.is_empty() {
        return;
    }
    let _param_writes = crate::parser::param_writes_summary(data);
    let _written_params = crate::use_analysis::written_params_summary(data);
    let removed = super::disturbance::removed_params_map(data);
    let disturbed = crate::keys::callee_disturb_enabled()
        .then(|| super::disturbance::nulled_params_map(data, Some(database)));
    let own_types = if candidates
        .iter()
        .any(|&d| super::disturbance::closure_param(&data.body(d).variables).is_some())
    {
        captured_types(data)
    } else {
        HashMap::default()
    };
    let mut plans: Vec<(u32, CaptureKeeps, Option<Function>)> = Vec::new();
    for d in candidates {
        crate::data::checkpoint_def("parse/reshape-refusals/capture-keeps", data, d);
        let named = NamedCaptures::write(data, database, d, &own_types);
        let def = data.def(d);
        let def_body = data.body(d);
        let vars = named.as_ref().map_or(&def_body.variables, |n| &n.vars);
        let found = ViewWalk::capture_keeps(
            &def_body.code,
            vars,
            data,
            &removed,
            disturbed.as_ref(),
            database,
            def.position.line,
        );
        let names = named.map(|n| n.put_back(data, d));
        if !found.confirmed.is_empty() || !found.past.is_empty() || !found.grouped.is_empty() {
            plans.push((d, found, names));
        }
    }
    for (d, mut found, names) in plans {
        let mut plan = write_through_places(data, d, &found);
        if !found.past.is_empty() {
            let past = found.past.iter().copied().collect();
            let mut dropped = Vec::new();
            drop_write_backs(&mut data.bodies[d as usize].code, &past, &mut dropped);
            found.written(&dropped);
        }
        let vars = names.as_ref().unwrap_or(&data.body(d).variables);
        report_kept(data, d, vars, &found.noted);
        if !found.grouped.is_empty() {
            let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
            let vars = &data.bodies[d as usize].variables;
            respell_appends(&mut code, &found.grouped, vars, data);
            data.bodies[d as usize].code = code;
        }
        if !found.confirmed.is_empty() || !plan.stmts.is_empty() {
            write_keeps(data, database, d, found.confirmed, &mut plan);
        }
    }
}

/// The type of each variable a closure captured, by the lambda and the field of its record: the
/// field itself has the type it is STORED as (a list's is its element), so it is read off the
/// variable the function around put there.
fn captured_types(data: &Data) -> HashMap<(u32, i32), Type> {
    let mut out: HashMap<(u32, i32), Type> = HashMap::default();
    // What a closure inside a closure captured of what that one captured.
    let mut handed_on: Vec<((u32, i32), (u32, i32))> = Vec::new();
    let get_dbref = data.def_nr("OpGetDbRef");
    for b in 0..data.definitions() {
        let vars = &data.body(b).variables;
        data.body(b).code.walk(&mut |n| {
            let Some((lambda, fills)) = crate::use_analysis::closure_build(n, data) else {
                return;
            };
            for (off, from) in fills {
                match from.unspan() {
                    Value::Var(v) if *v < vars.count() => {
                        out.entry((lambda, off))
                            .or_insert_with(|| vars.tp(*v).peel_link().without_deps());
                    }
                    Value::Call(g, args) if *g == get_dbref => {
                        if let Some(Value::Int(at)) = args.get(1).map(Value::unspan) {
                            handed_on.push(((lambda, off), (b, *at)));
                        }
                    }
                    _ => {}
                }
            }
        });
    }
    for _ in 0..handed_on.len() {
        for (to, from) in &handed_on {
            if let (Some(tp), false) = (out.get(from).cloned(), out.contains_key(to)) {
                out.insert(*to, tp);
            }
        }
    }
    out
}

/// `@FR-L-CapWrite` — a closure's body while the walk reads it: what it captured is read off the
/// closure's record (`OpGetDbRef(__closure, off)`), and the walk follows a place to a VARIABLE.  So
/// each captured one stands there by its own name, and so does a temp the lowering reads it into
/// (a `match`'s subject, what a `&` parameter is handed), which is that variable and no place
/// inside it.  A node changes where it is, and back.
struct NamedCaptures {
    vars: Function,
    closure: u16,
    /// The variable and the offset in the record of each captured one.
    captured: Vec<(u16, i32)>,
    /// The nodes that named such a temp, each with that temp.
    temps: HashMap<*const Value, u16>,
}

impl NamedCaptures {
    /// `None` where `d` is no closure, or reads nothing it captured.
    fn write(
        data: &mut Data,
        database: &crate::database::Stores,
        d: u32,
        own_types: &HashMap<(u32, i32), Type>,
    ) -> Option<Self> {
        let closure = super::disturbance::closure_param(&data.body(d).variables)?;
        let record = data.def(data.def(d).closure_record());
        let fields: Vec<(i32, String, Type)> = (0u16..)
            .zip(record.attributes())
            .map(|(i, a)| {
                let at = i32::from(database.field_position(record.known_type(), i));
                let tp = own_types.get(&(d, at)).unwrap_or(&a.typedef);
                (at, a.name.clone(), tp.clone())
            })
            .collect();
        let mut vars = Function::copy(&data.body(d).variables);
        let mut captured: Vec<(u16, i32)> = Vec::new();
        let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
        super::disturbance::name_captures(&mut code, closure, data, &mut |off| {
            if let Some(&(v, _)) = captured.iter().find(|(_, at)| *at == off) {
                return v;
            }
            let none = Type::Unknown(0);
            let (name, tp) = fields
                .iter()
                .find(|(at, _, _)| *at == off)
                .map_or(("", &none), |(_, name, tp)| (name, tp));
            let v = vars.add_captured(name, tp);
            captured.push((v, off));
            v
        });
        let mut temps = HashMap::default();
        let made: Vec<u16> = (0..data.body(d).variables.count())
            .filter(|&v| vars.is_compiler_generated(v) && !vars.is_argument(v))
            .collect();
        for temp in made {
            let Some(of) = whole_of(&code, temp, &captured) else {
                continue;
            };
            // What a loop reads its elements from is told by the temp's source.
            let views = vars.tp(temp).without_deps().depending(of);
            vars.set_type(temp, views);
            // A loop walks its list through a temp outside a closure as well (`_vector_1 = v`).
            if matches!(vars.tp(temp).base(), Type::Vector(..)) {
                continue;
            }
            code.map_nodes(&mut |n| {
                if matches!(n, Value::Var(v) if *v == temp) {
                    *n = Value::Var(of);
                    temps.insert(std::ptr::from_ref(&*n), temp);
                }
            });
        }
        data.bodies[d as usize].code = code;
        (!captured.is_empty()).then_some(Self {
            vars,
            closure,
            captured,
            temps,
        })
    }

    /// Write the reads as they were; answers the names the walk's findings speak of.
    fn put_back(self, data: &mut Data, d: u32) -> Function {
        let get = data.def_nr("OpGetDbRef");
        data.bodies[d as usize].code.map_nodes(&mut |n| {
            let Value::Var(v) = *n else { return };
            if let Some(&temp) = self.temps.get(&std::ptr::from_ref(&*n)) {
                *n = Value::Var(temp);
            } else if let Some(&(_, off)) = self.captured.iter().find(|(c, _)| *c == v) {
                *n = Value::Call(get, vec![Value::Var(self.closure), Value::Int(off)]);
            }
        });
        self.vars
    }
}

/// The captured variable that `temp` is in all of `code`: each bind of it is that one.
fn whole_of(code: &Value, temp: u16, captured: &[(u16, i32)]) -> Option<u16> {
    let mut whole = None;
    let mut only = true;
    code.walk(&mut |n| {
        if let Value::Set(v, rhs) = n
            && *v == temp
        {
            match rhs.unspan() {
                Value::Null => {}
                Value::Var(c) if captured.iter().any(|(v, _)| v == c) => {
                    only &= whole.is_none_or(|w| w == *c);
                    whole = Some(*c);
                }
                _ => only = false,
            }
        }
    });
    whole.filter(|_| only)
}

/// `@FR-B-View`, `@FR-B-Disturb` — a capture whose place was disturbed holds a copy from there on,
/// and the author is told where a later write goes to that copy.
fn report_kept(data: &Data, d: u32, vars: &Function, noted: &[(u16, Disturbance, bool)]) {
    for (v, cause, written) in noted.iter().filter(|(_, cause, _)| !cause.covers) {
        report_materialised_view(
            data,
            cause.reported_cause(),
            vars.name(*v),
            vars.name(cause.container),
            &data.def(d).original_name(),
            disturbance_via(data, cause).as_deref(),
            disturbance_site(data, d, cause),
            *written,
            vars.var_source(*v),
            vars.was_loop_var(*v),
        );
    }
}

/// Drop the write backs among the statements `past` (the parser's `text_mirror` blocks).  In place,
/// so the statements around them stay where the walk met them.  `captures` takes the capture of
/// each.
fn drop_write_backs(code: &mut Value, past: &HashSet<*const Value>, captures: &mut Vec<u16>) {
    let dropped = matches!(&*code, Value::Block(b) if b.name == "text_mirror"
        && (past.contains(&std::ptr::from_ref(&*code))
            || b.operators.iter().any(|o| past.contains(&std::ptr::from_ref(o)))));
    if dropped {
        if let Value::Block(b) = &*code {
            captures.extend(super::scan::mirrored_binding(b));
        }
        *code = Value::Null;
    } else {
        code.for_each_child_mut(&mut |c| drop_write_backs(c, past, captures));
    }
}

/// The appends `writes` go to the capture itself (`Scopes::respelled_group_write`'s spelling).
/// In place, as [`drop_write_backs`].
fn respell_appends(code: &mut Value, writes: &[*const Value], vars: &Function, data: &Data) {
    if writes.contains(&std::ptr::from_ref(&*code))
        && let Some((binding, _)) = group_append(code, vars, data)
        && let Some(Value::Call(_, args)) = append_call(code)
    {
        let n = args.len();
        args[0] = Value::Var(binding);
        args[n - 2] = Value::Int(i32::from(vars.group_write_views[&binding]));
        args[n - 1] = Value::Int(i32::from(u16::MAX));
        return;
    }
    code.for_each_child_mut(&mut |c| respell_appends(c, writes, vars, data));
}

/// The call of the append `node` is.
fn append_call(node: &mut Value) -> Option<&mut Value> {
    match node {
        Value::Set(_, rhs) => Some(rhs.unspan_mut()),
        Value::Call(..) => Some(node),
        _ => None,
    }
}

/// `_elm = OpNewRecord(owner, T, f)` and `OpFinishRecord(owner, _elm, T, f)` where the element
/// is one of a linked group's capture and `owner` is the record the group lies in (loft#1664):
/// the capture, and whether the element is made here.
pub(super) fn group_append(node: &Value, vars: &Function, data: &Data) -> Option<(u16, bool)> {
    let (call, elm) = match node {
        Value::Set(elm, rhs) => (rhs.unspan(), Some(*elm)),
        Value::Call(..) => (node, None),
        _ => return None,
    };
    let Value::Call(d, args) = call else {
        return None;
    };
    let made = match (data.def(*d).name(), elm, &args[..]) {
        ("OpNewRecord", Some(e), [_, _, _]) => e,
        ("OpFinishRecord", None, [_, e, _, _]) => match e.unspan() {
            Value::Var(e) => *e,
            _ => return None,
        },
        _ => return None,
    };
    let binding = vars
        .tp(made)
        .depend()
        .into_iter()
        .find(|b| vars.group_write_views.contains_key(b))?;
    let own = matches!(args[0].unspan(), Value::Var(x) if *x == binding);
    (!own).then_some((binding, elm.is_some()))
}

/// Give each capture of `found` its local, and write `keep = capture; capture = keep` in front
/// of each statement that ends it.
fn write_keeps(
    data: &mut Data,
    database: &mut crate::database::Stores,
    d: u32,
    mut found: Vec<(*const Value, u16)>,
    planned: &mut Plan,
) {
    found.sort_by_key(|&(_, v)| v);
    let mut keeps: Vec<(u16, u16)> = Vec::new();
    let plan = &mut planned.stmts;
    for (at, v) in found {
        let k = if let Some(&(_, k)) = keeps.iter().find(|(c, _)| *c == v) {
            k
        } else {
            let vars = &mut data.bodies[d as usize].variables;
            let tp = vars.tp(v).without_deps();
            let k = vars.add_temp_var(&format!("{KEEP}{}", vars.count()), &tp);
            let view = vars.tp(v).joined_deps(&tp.depending(k));
            vars.set_type(v, view);
            keeps.push((v, k));
            k
        };
        let stmts = plan.entry(at).or_default();
        let row = data.bodies[d as usize]
            .variables
            .tp(v)
            .base()
            .heap_def_nr()
            .map(|r| i32::from(data.def(r).known_type()));
        // A record copies at the bind, and the capture is a place in the copy; a collection's
        // copy is written out.
        if let Some(row) = row {
            stmts.push(v_set(k, Value::Var(v)));
            let place = vec![Value::Var(k), Value::Int(0), Value::Int(row)];
            stmts.push(v_set(v, Value::Call(data.def_nr("OpGetField"), place)));
        } else {
            let tp = data.bodies[d as usize].variables.tp(v).clone();
            if let Some(row) = super::scan_set::keyed_type_id(database, data, &tp) {
                let row = i32::from(row);
                let copy = vec![Value::Var(v), Value::Var(k), Value::Int(row)];
                stmts.push(Value::Call(data.def_nr("OpReplaceKeyed"), copy));
            } else {
                let elem = match tp.base() {
                    Type::Vector(inner, _) => data.vector_element_type(inner, database),
                    _ => None,
                };
                let elem = Value::Int(elem.map_or(0, i32::from));
                let copy = vec![Value::Var(k), Value::Var(v), elem];
                stmts.push(Value::Call(data.def_nr("OpReplaceVector"), copy));
            }
            stmts.push(v_set(v, Value::Var(k)));
        }
    }
    let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
    insert_before(&mut code, plan);
    // Null from the entry, so the release at the end holds on every path.
    if let Value::Block(b) = code.unspan_mut() {
        for k in keeps
            .into_iter()
            .map(|(_, k)| k)
            .chain(planned.nulls.drain(..))
            .rev()
        {
            b.operators.insert(0, v_set(k, Value::Null));
        }
    }
    data.bodies[d as usize].code = code;
}

/// The statements to write in front of the ones that need them, and the locals that are null from
/// the entry of the body.
#[derive(Default)]
struct Plan {
    stmts: HashMap<*const Value, Vec<Value>>,
    nulls: Vec<u16>,
}

/// `@FR-P-Cap-View` — a `text` capture written where only SOME paths gave its place a new value:
/// on the others the write is the subject's.  The write back goes through a view of the slot,
/// taken where the capture is bound, and a statement that ends the capture first points that view
/// at a cell of its own:
///
/// ```text
/// match e { A { t } => { if c { e = B; }  t += "y"; }, … }
///
///   __text_place_1 = <the slot of e.t>;  t = e.t
///   if c { __text_place_1 = <a cell>;  e = B; }
///   t += "y";  __text_place_1 = t
/// ```
///
/// `LOFT_NO_TEXT_CAPTURE_PLACE=1` drops the write back on every path.
fn write_through_places(data: &mut Data, d: u32, found: &CaptureKeeps) -> Plan {
    let mut plan = Plan::default();
    let cell = data.made_nr(TEXT_CELL);
    if found.halves.is_empty()
        || cell == u32::MAX
        || crate::env_once!(crate::keys::env_set("LOFT_NO_TEXT_CAPTURE_PLACE"))
    {
        return plan;
    }
    let row = Value::Int(i32::from(data.def(cell).known_type()));
    let get_field = data.def_nr("OpGetField");
    let get_text = data.def_nr("OpGetText");
    let past: HashSet<*const Value> = found.past.iter().copied().collect();
    let mut code = std::mem::replace(&mut data.bodies[d as usize].code, Value::Null);
    let mut captures: Vec<u16> = found.halves.iter().map(|&(_, v)| v).collect();
    captures.sort_unstable();
    captures.dedup();
    for v in captures {
        let mut binds = Vec::new();
        text_binds(&code, v, get_text, &mut binds);
        let count = {
            let mut n = 0;
            code.walk(&mut |s| n += usize::from(binds_text(s, v, get_text).is_some()));
            n
        };
        // Only where each bind of the capture is a statement the view can stand in front of.
        if binds.is_empty() || binds.len() != count {
            continue;
        }
        let vars = &mut data.bodies[d as usize].variables;
        let mut deps = Vec::new();
        for (_, args) in &binds {
            args[0].walk(&mut |n| {
                if let Value::Var(x) = n
                    && !deps.contains(x)
                {
                    deps.push(*x);
                }
            });
        }
        let own = Type::Reference(cell, crate::data::Deps::none());
        let spare = vars.add_temp_var(&format!("{KEEP}{}", vars.count()), &own);
        deps.insert(0, spare);
        let viewed = own.with_deps(&crate::data::Deps::frame(deps));
        let place = vars.add_temp_var(&format!("{PLACE}{}", vars.count()), &viewed);
        vars.set_skip_free(place);
        plan.nulls.push(spare);
        for (at, args) in binds {
            let slot = vec![args[0].clone(), args[1].clone(), row.clone()];
            plan.stmts
                .entry(at)
                .or_default()
                .push(v_set(place, Value::Call(get_field, slot)));
        }
        for &(at, _) in found.halves.iter().filter(|&&(_, c)| c == v) {
            let made = vec![Value::Var(spare), row.clone()];
            let slot = vec![Value::Var(spare), Value::Int(0), row.clone()];
            plan.stmts.entry(at).or_default().extend([
                Value::Call(data.def_nr("OpDatabase"), made),
                Value::Call(
                    data.def_nr("OpSetText"),
                    vec![Value::Var(spare), Value::Int(0), Value::Text(String::new())],
                ),
                v_set(place, Value::Call(get_field, slot)),
            ]);
        }
        write_back_to(&mut code, v, place, &past);
    }
    data.bodies[d as usize].code = code;
    plan
}

/// The arguments of the `OpGetText` that `node` binds the capture `v` to.
fn binds_text(node: &Value, v: u16, get_text: u32) -> Option<&Vec<Value>> {
    match node {
        Value::Set(x, rhs) if *x == v => match rhs.unspan() {
            Value::Call(g, args) if *g == get_text && args.len() == 2 => Some(args),
            _ => None,
        },
        _ => None,
    }
}

/// The binds of `v` in `code` that are statements of a block.
fn text_binds(code: &Value, v: u16, get_text: u32, out: &mut Vec<(*const Value, Vec<Value>)>) {
    if let Value::Block(b) | Value::Loop(b) = code {
        for o in &b.operators {
            if let Some(args) = binds_text(o.unspan(), v, get_text) {
                out.push((std::ptr::from_ref(o), args.clone()));
            }
        }
    }
    if let Value::Insert(ops) = code {
        for o in ops {
            if let Some(args) = binds_text(o.unspan(), v, get_text) {
                out.push((std::ptr::from_ref(o), args.clone()));
            }
        }
    }
    code.for_each_child(&mut |c| text_binds(c, v, get_text, out));
}

/// The write backs of `v` among the statements `past` go to the slot `place` views.  They are no
/// [`drop_write_backs`]'s any more: the block's name says so.
fn write_back_to(code: &mut Value, v: u16, place: u16, past: &HashSet<*const Value>) {
    let here = std::ptr::from_ref(&*code);
    if let Value::Block(b) = code
        && b.name == "text_mirror"
        && (past.contains(&here)
            || b.operators
                .iter()
                .any(|o| past.contains(&std::ptr::from_ref(o))))
        && super::scan::mirrored_binding(b) == Some(v)
        && let [Value::Call(_, args)] = b.operators.as_mut_slice()
    {
        args[0] = Value::Var(place);
        args[1] = Value::Int(0);
        b.name = "text_place";
        return;
    }
    code.for_each_child_mut(&mut |c| write_back_to(c, v, place, past));
}

/// Insert the statements of `plan` in front of the statement each names.
fn insert_before(code: &mut Value, plan: &HashMap<*const Value, Vec<Value>>) {
    code.for_each_child_mut(&mut |c| insert_before(c, plan));
    let find = |o: &Value| {
        plan.get(&std::ptr::from_ref(o))
            .or_else(|| plan.get(&std::ptr::from_ref(o.unspan())))
    };
    match code {
        Value::Block(b) | Value::Loop(b) => insert_in(&mut b.operators, &find),
        Value::Insert(ops) => insert_in(ops, &find),
        // An arm that is one statement: the arm's value stays its last.
        Value::If(_, t, e) => {
            for arm in [t, e] {
                if let Some(stmts) = find(arm) {
                    let mut ops = stmts.clone();
                    ops.push(std::mem::replace(&mut **arm, Value::Null));
                    **arm = Value::Insert(ops);
                }
            }
        }
        _ => {}
    }
}

fn insert_in<'p>(ops: &mut Vec<Value>, find: &impl Fn(&Value) -> Option<&'p Vec<Value>>) {
    let mut at: Vec<(usize, &Vec<Value>)> = Vec::new();
    for (k, o) in ops.iter().enumerate() {
        if let Some(stmts) = find(o) {
            at.push((k, stmts));
        }
    }
    for (k, stmts) in at.into_iter().rev() {
        ops.splice(k..k, stmts.iter().cloned());
    }
}
