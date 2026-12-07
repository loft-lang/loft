// Copyright (c) 2022-2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! @C191 (`@FR-B-Ref-Reshape`, `@FR-B-Disturb`) — a `&` link to an element follows its element
//! across a GROWTH in its own frame (@PLN236 C13 step 1).
//!
//! A growth copies its container's elements to a new allocation and changes no position: the
//! element a link named at position `i` is at position `i` after it.  So a link bound by a pure
//! projection — `e = &v[i]`, `e = &c.teams[1].parts[k]`, over locals not written since — is
//! bound again by the same projection right after the growth statement, and names its element
//! there.  The compiler writes that bind; nothing is kept or tested at run time.
//!
//! Which statements qualify is the view walk's answer, read in its re-aim mode
//! ([`super::view_walk::ViewWalk::link_reaims`]): a growth made inline, in source order (not a
//! loop's edge), by a statement that does not itself name the link, under a link no other
//! event has ended.  Any other event — a removal, an insert, a reorder, a new value, a callee's
//! disturbance — still ends the link, and the refusal reads the rewritten body as it read the
//! old one.

use crate::data::{Data, Value};
use crate::variables::Function;
use std::collections::{HashMap, HashSet};

/// A link's bind: the projection, the statement that binds it, and the integer locals the
/// projection reads that were written after the bind — a re-bind reads each from a copy taken
/// at the bind (`k = 1; e = &v[k]; k = 2; v += [x]` names `v[1]` again).
#[derive(Clone, PartialEq)]
pub(super) struct Bind {
    pub rhs: Value,
    pub at: *const Value,
    pub saved: Vec<u16>,
}

/// A re-bind to write: after `after`, `link = rhs`, reading each of `saved` from its copy taken
/// before `at`.
pub(super) struct Rebind {
    pub after: *const Value,
    pub link: u16,
    pub bind: Bind,
}

/// The re-aim mode's state inside one walk.
#[derive(Default)]
pub(super) struct Reaim {
    /// A link → its bind, while it still names its element by that projection.
    pub binds: HashMap<u16, Bind>,
    /// A link → the growth statements since its bind that a use has not yet confirmed.
    pub pending: HashMap<u16, Vec<*const Value>>,
    /// A link whose bind a later event ended → the growths it was followed across before
    /// that event, with the bind: at each of them the projection still named the element, so
    /// a later use writes their re-binds, and the refusal then meets the event that ended it.
    pub ended: HashMap<u16, Vec<(*const Value, Bind)>>,
    /// The re-binds to write.
    pub confirmed: Vec<Rebind>,
    /// Each statement a block holds, by its own address and its unspanned one, so a re-bind
    /// can be written after it.
    pub placeable: HashSet<*const Value>,
}

impl Reaim {
    pub fn of(code: &Value) -> Self {
        let mut placeable = HashSet::new();
        code.walk(&mut |n| {
            let ops = match n {
                Value::Block(b) | Value::Loop(b) => &b.operators,
                _ => return,
            };
            for o in ops {
                placeable.insert(std::ptr::from_ref(o));
                placeable.insert(std::ptr::from_ref(o.unspan()));
            }
        });
        Reaim {
            placeable,
            ..Reaim::default()
        }
    }

    /// Before `stmt`'s own effects: a link it names that a growth left pending is used here
    /// (confirmed), or bound again (dropped: the new bind names its own place).
    pub fn at_statement(&mut self, stmt: &Value) {
        if self.pending.is_empty() && self.ended.is_empty() {
            return;
        }
        let rebound = match stmt.unspan() {
            Value::Set(v, rhs) if !mentions(rhs, *v) => Some(*v),
            _ => None,
        };
        if let Some(e) = rebound {
            self.ended.remove(&e);
        }
        let ended: Vec<u16> = self.ended.keys().copied().collect();
        for e in ended {
            if Some(e) != rebound
                && mentions(stmt, e)
                && let Some(at) = self.ended.remove(&e)
            {
                for (s, bind) in at {
                    self.confirm(s, e, bind);
                }
            }
        }
        let links: Vec<u16> = self.pending.keys().copied().collect();
        for e in links {
            if Some(e) == rebound {
                self.pending.remove(&e);
            } else if mentions(stmt, e)
                && let Some(at) = self.pending.remove(&e)
                && let Some(bind) = self.binds.get(&e)
            {
                let bind = bind.clone();
                for s in at {
                    self.confirm(s, e, bind.clone());
                }
            }
        }
    }

    fn confirm(&mut self, after: *const Value, link: u16, bind: Bind) {
        if !self
            .confirmed
            .iter()
            .any(|r| r.after == after && r.link == link)
        {
            self.confirmed.push(Rebind { after, link, bind });
        }
    }

    /// After `stmt`: a local it writes ends every bind that reads it; a `&` element link it
    /// binds by a pure projection is recorded.  `is_view` answers whether a local is itself an
    /// open view, whose place a re-bind could not read again.
    pub fn after_statement(
        &mut self,
        stmt: &Value,
        function: &Function,
        data: &Data,
        is_view: &dyn Fn(u16) -> bool,
    ) {
        let written = super::index_proof::written_vars(stmt, data);
        self.end_written(&written, function);
        if let Value::Set(e, rhs) = stmt.unspan()
            && function.is_amp_link(*e)
            && pure_element_projection(rhs, data)
            && !mentions(rhs, *e)
            && !locals_of(rhs).iter().any(|v| is_view(*v))
        {
            let bind = Bind {
                rhs: (**rhs).clone(),
                at: std::ptr::from_ref(stmt),
                saved: Vec::new(),
            };
            self.binds.insert(*e, bind);
            self.pending.remove(e);
        }
    }

    /// The locals in `written` were written: a bind of one of them ends, and a bind whose
    /// projection reads one keeps it from a copy taken at the bind where the local is an
    /// integer and the bind's statement can be preceded by the copy; otherwise it ends.
    fn end_written(&mut self, written: &HashSet<u16>, function: &Function) {
        if written.is_empty() {
            return;
        }
        let placeable = &self.placeable;
        let mut dropped = Vec::new();
        self.binds.retain(|e, bind| {
            if written.contains(e) {
                return false;
            }
            for x in locals_of(&bind.rhs) {
                if !written.contains(&x) || bind.saved.contains(&x) {
                    continue;
                }
                if !placeable.contains(&bind.at)
                    || !matches!(function.tp(x).base(), crate::data::Type::Integer(_))
                    || function.is_amp_link(x)
                {
                    dropped.push((*e, bind.clone()));
                    return false;
                }
                bind.saved.push(x);
            }
            true
        });
        for (e, bind) in dropped {
            if let Some(at) = self.pending.remove(&e) {
                self.ended
                    .entry(e)
                    .or_default()
                    .extend(at.into_iter().map(|s| (s, bind.clone())));
            }
        }
        self.pending.retain(|e, _| self.binds.contains_key(e));
    }

    /// A loop: the binds its body may re-bind, or whose locals it writes, end at its entry,
    /// since the body runs again after them.  The binds left are the state each walk of the
    /// body starts from (`start_pass`) and the state after the loop (`leave_loop`): a bind
    /// made inside the body does not cross the back edge or the exit.
    pub fn enter_loop(
        &mut self,
        stmt: &Value,
        data: &Data,
        function: &Function,
    ) -> HashMap<u16, Bind> {
        let written = super::index_proof::written_vars(stmt, data);
        self.end_written(&written, function);
        self.binds.clone()
    }

    pub fn start_pass(&mut self, entry: &HashMap<u16, Bind>) {
        self.binds.clone_from(entry);
    }

    pub fn leave_loop(&mut self, entry: HashMap<u16, Bind>) {
        self.binds = entry;
        self.pending.retain(|e, _| self.binds.contains_key(e));
    }

    /// The two arms of an `if` walked from `entry`: each ended with its own binds, and after
    /// the `if` a bind holds where both arms agree on it — or the one arm's, where the other
    /// returns.
    pub fn merge_arms(&mut self, ends: [HashMap<u16, Bind>; 2], kept: Option<usize>) {
        let [t, e] = ends;
        self.binds = match kept {
            Some(0) => t,
            Some(_) => e,
            // Where the arms agree on the projection and its statement, a copy one arm needs
            // is taken at the bind for both.
            None => t
                .into_iter()
                .filter_map(|(v, mut bind)| {
                    let other = e.get(&v)?;
                    if other.rhs != bind.rhs || other.at != bind.at {
                        return None;
                    }
                    for x in &other.saved {
                        if !bind.saved.contains(x) {
                            bind.saved.push(*x);
                        }
                    }
                    Some((v, bind))
                })
                .collect(),
        };
        self.pending.retain(|e, _| self.binds.contains_key(e));
    }
}

/// Does every growth in `stmt` keep its container's positions — an append, never an insert
/// (`OpInsertVector` shifts the elements after it) or a keyed fill (a `sorted` or `index`
/// places by key)?  The growths are `disturbance::grown_containers`'s.
pub(super) fn appends_only(stmt: &Value, data: &Data) -> bool {
    let mut ok = true;
    stmt.walk(&mut |n| {
        if let Value::Call(d, _) = n
            && matches!(
                data.def(*d).name(),
                "OpInsertVector" | "OpFillKeyed" | "OpHashAdd" | "OpSetKeyed"
            )
        {
            ok = false;
        }
    });
    ok
}

/// Is `rhs` a place reached by field reads and at least one element read, from locals and
/// constants — an element or an in-line field of one, by a projection that reads its place
/// again when it is evaluated again?
fn pure_element_projection(rhs: &Value, data: &Data) -> bool {
    fn pure(v: &Value, data: &Data, elements: &mut u8) -> bool {
        match v.unspan() {
            Value::Var(_) | Value::Int(_) | Value::Long(_) => true,
            Value::Call(d, args) => {
                let name = data.def(*d).name();
                match name {
                    "OpGetVector" => *elements = elements.saturating_add(1),
                    "OpGetField" => {}
                    _ => return false,
                }
                args.iter().all(|a| pure(a, data, elements))
            }
            _ => false,
        }
    }
    let mut elements = 0;
    pure(rhs, data, &mut elements) && elements > 0
}

fn locals_of(v: &Value) -> Vec<u16> {
    let mut out = Vec::new();
    v.walk(&mut |n| {
        if let Value::Var(x) = n {
            out.push(*x);
        }
    });
    out
}

fn mentions(v: &Value, var: u16) -> bool {
    let mut found = false;
    v.walk(&mut |n| {
        if matches!(n, Value::Var(x) if *x == var) {
            found = true;
        }
    });
    found
}

/// The statements to write into one body, by the address of the statement they go next to.
#[derive(Default)]
struct Plan {
    /// After the statement: `link = projection`.
    after: HashMap<*const Value, Vec<(u16, Value)>>,
    /// Before the statement (a bind): `copy = local`.
    before: HashMap<*const Value, Vec<(u16, u16)>>,
}

/// Write the plan into `code`.
fn insert_rebinds(code: &mut Value, plan: &Plan) {
    code.for_each_child_mut(&mut |c| insert_rebinds(c, plan));
    let ops = match code {
        Value::Block(b) | Value::Loop(b) => &mut b.operators,
        // A span's statement is its child, which the recursion above has written into.
        Value::Span(_) => return,
        _ => return,
    };
    let mut edits: Vec<(usize, Vec<Value>)> = Vec::new();
    for (k, o) in ops.iter().enumerate() {
        if let Some(binds) = find(&plan.after, o) {
            let sets = binds
                .into_iter()
                .map(|(e, rhs)| Value::Set(e, Box::new(rhs)))
                .collect();
            edits.push((k + 1, sets));
        }
        if let Some(copies) = find(&plan.before, o) {
            let sets = copies
                .into_iter()
                .map(|(c, x)| Value::Set(c, Box::new(Value::Var(x))))
                .collect();
            edits.push((k, sets));
        }
    }
    edits.sort_by_key(|(k, _)| *k);
    for (k, sets) in edits.into_iter().rev() {
        for s in sets.into_iter().rev() {
            ops.insert(k, s);
        }
    }
}

/// The entry of `m` for statement `o`, by its address or its unspanned one.
fn find<T: Clone>(m: &HashMap<*const Value, Vec<T>>, o: &Value) -> Option<Vec<T>> {
    m.get(&std::ptr::from_ref(o))
        .or_else(|| m.get(&std::ptr::from_ref(o.unspan())))
        .cloned()
}

/// `v` with each local `from` read as `to`.
fn renamed(v: &Value, map: &HashMap<u16, u16>) -> Value {
    let mut out = v.clone();
    fn go(n: &mut Value, map: &HashMap<u16, u16>) {
        if let Value::Var(x) = n
            && let Some(to) = map.get(x)
        {
            *x = *to;
        }
        n.for_each_child_mut(&mut |c| go(c, map));
    }
    go(&mut out, map);
    out
}

/// `LOFT_NO_LINK_REAIM=1` leaves every link a growth ends refused, as before @C191.
pub(crate) fn enabled() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_LINK_REAIM").is_some())
}

/// @C191 — re-bind each `&` element link after the growths in its own frame that leave it
/// naming its element, on the parser's bodies before the refusal reads them.
pub(crate) fn rewrite_program(data: &mut Data, database: &crate::database::Stores) {
    if !enabled() {
        return;
    }
    let candidates: Vec<u32> = (0..data.definitions())
        .filter(|&d| {
            let def = data.def(d);
            matches!(def.def_type, crate::data::DefType::Function)
                && !def.variables.done
                && !matches!(def.code, Value::Null)
                && (0..def.variables.count()).any(|v| def.variables.is_amp_link(v))
        })
        .collect();
    if candidates.is_empty() {
        return;
    }
    let removed = super::disturbance::removed_params_map(data);
    let disturbed = crate::keys::callee_disturb_enabled()
        .then(|| super::disturbance::disturbed_params_map(data, Some(database)));
    let mut plans: Vec<(u32, Vec<super::link_reaim::Rebind>)> = Vec::new();
    for d in candidates {
        let def = data.def(d);
        let found = super::view_walk::ViewWalk::link_reaims(
            &def.code,
            &def.variables,
            data,
            &removed,
            disturbed.as_ref(),
            database,
            def.position.line,
        );
        if !found.is_empty() {
            plans.push((d, found));
        }
    }
    for (d, found) in plans {
        let mut plan = Plan::default();
        // One copy per bind and local, shared by every re-bind of that bind.
        let mut copies: HashMap<(*const Value, u16), u16> = HashMap::new();
        for r in found {
            let mut map = HashMap::new();
            for &x in &r.bind.saved {
                let c = *copies.entry((r.bind.at, x)).or_insert_with(|| {
                    let vars = &mut data.definitions[d as usize].variables;
                    let tp = vars.tp(x).clone();
                    let c = vars.add_temp_var(&format!("__link_at_{x}_{}", vars.count()), &tp);
                    plan.before.entry(r.bind.at).or_default().push((c, x));
                    c
                });
                map.insert(x, c);
            }
            let rhs = renamed(&r.bind.rhs, &map);
            plan.after.entry(r.after).or_default().push((r.link, rhs));
        }
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        insert_rebinds(&mut code, &plan);
        data.definitions[d as usize].code = code;
    }
}
