// Copyright (c) 2022-2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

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

/// The re-aim mode's state inside one walk.
#[derive(Default)]
pub(super) struct Reaim {
    /// A link → the projection it was bound by, while every local it reads is unwritten.
    pub binds: HashMap<u16, Value>,
    /// A link → the growth statements since its bind that a use has not yet confirmed.
    pub pending: HashMap<u16, Vec<*const Value>>,
    /// The re-binds to write: after the statement, the link, by its projection.
    pub confirmed: Vec<(*const Value, u16, Value)>,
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
        if self.pending.is_empty() {
            return;
        }
        let rebound = match stmt.unspan() {
            Value::Set(v, rhs) if !mentions(rhs, *v) => Some(*v),
            _ => None,
        };
        let links: Vec<u16> = self.pending.keys().copied().collect();
        for e in links {
            if Some(e) == rebound {
                self.pending.remove(&e);
            } else if mentions(stmt, e)
                && let Some(at) = self.pending.remove(&e)
                && let Some(rhs) = self.binds.get(&e)
            {
                for s in at {
                    if !self.confirmed.iter().any(|(p, l, _)| *p == s && *l == e) {
                        self.confirmed.push((s, e, rhs.clone()));
                    }
                }
            }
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
        if !written.is_empty() {
            self.binds
                .retain(|e, rhs| !written.contains(e) && !reads_any(rhs, &written));
            self.pending.retain(|e, _| self.binds.contains_key(e));
        }
        if let Value::Set(e, rhs) = stmt.unspan()
            && function.is_amp_link(*e)
            && pure_element_projection(rhs, data)
            && !mentions(rhs, *e)
            && !locals_of(rhs).iter().any(|v| is_view(*v))
        {
            self.binds.insert(*e, (**rhs).clone());
            self.pending.remove(e);
        }
    }

    /// A loop: the binds its body may re-bind, or whose locals it writes, end at its entry,
    /// since the body runs again after them.  The binds left are the state each walk of the
    /// body starts from (`start_pass`) and the state after the loop (`leave_loop`): a bind
    /// made inside the body does not cross the back edge or the exit.
    pub fn enter_loop(&mut self, stmt: &Value, data: &Data) -> HashMap<u16, Value> {
        let written = super::index_proof::written_vars(stmt, data);
        self.binds
            .retain(|e, rhs| !written.contains(e) && !reads_any(rhs, &written));
        self.pending.retain(|e, _| self.binds.contains_key(e));
        self.binds.clone()
    }

    pub fn start_pass(&mut self, entry: &HashMap<u16, Value>) {
        self.binds.clone_from(entry);
    }

    pub fn leave_loop(&mut self, entry: HashMap<u16, Value>) {
        self.binds = entry;
        self.pending.retain(|e, _| self.binds.contains_key(e));
    }

    /// The two arms of an `if` walked from `entry`: each ended with its own binds, and after
    /// the `if` a bind holds where both arms agree on it — or the one arm's, where the other
    /// returns.
    pub fn merge_arms(&mut self, ends: [HashMap<u16, Value>; 2], kept: Option<usize>) {
        let [t, e] = ends;
        self.binds = match kept {
            Some(0) => t,
            Some(_) => e,
            None => t
                .into_iter()
                .filter(|(v, rhs)| e.get(v) == Some(rhs))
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

fn reads_any(v: &Value, set: &HashSet<u16>) -> bool {
    locals_of(v).iter().any(|x| set.contains(x))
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

/// Write the re-binds into `code`: after each statement, `link = projection`.
fn insert_rebinds(code: &mut Value, at: &HashMap<*const Value, Vec<(u16, Value)>>) {
    code.for_each_child_mut(&mut |c| insert_rebinds(c, at));
    let ops = match code {
        Value::Block(b) | Value::Loop(b) => &mut b.operators,
        _ => return,
    };
    let mut after: Vec<(usize, Vec<(u16, Value)>)> = Vec::new();
    for (k, o) in ops.iter().enumerate() {
        let hit = at
            .get(&std::ptr::from_ref(o))
            .or_else(|| at.get(&std::ptr::from_ref(o.unspan())));
        if let Some(binds) = hit {
            after.push((k, binds.clone()));
        }
    }
    for (k, binds) in after.into_iter().rev() {
        for (e, rhs) in binds.into_iter().rev() {
            ops.insert(k + 1, Value::Set(e, Box::new(rhs)));
        }
    }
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
    let mut plans: Vec<(u32, HashMap<*const Value, Vec<(u16, Value)>>)> = Vec::new();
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
        if found.is_empty() {
            continue;
        }
        let mut at: HashMap<*const Value, Vec<(u16, Value)>> = HashMap::new();
        for (s, e, rhs) in found {
            at.entry(s).or_default().push((e, rhs));
        }
        plans.push((d, at));
    }
    for (d, at) in plans {
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        insert_rebinds(&mut code, &at);
        data.definitions[d as usize].code = code;
    }
}
