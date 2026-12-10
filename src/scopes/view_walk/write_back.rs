// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-R-WriteBack` (`@FR-B-Copy`) — a plain bind the function writes through, and then writes
//! back whole into its own place, keeps the view it was before the copy rule where no read can
//! tell the two apart: `e = ents[i]?; e.energy += 1; …; ents[i] = e`.  The binding is PENDING
//! from its bind to its write-back, and any of these takes the copy at once
//! (`ViewCause::WrittenThrough`, as a bind written through always did):
//!
//! - an exit that leaves the bind's block before the write-back (a `return`, a `break` or
//!   `continue` past the bind's loop, the block's end, a rebind of the binding);
//! - a write-back into another place, or after a variable of the place changed;
//! - another route reading a field the binding has written (a field read off an element of the
//!   container is compared offset by offset; anything else reads every field);
//! - a write through the binding after its write-back.
//!
//! Another route WRITING the place is the walk's own `Written` event: the write-back is a use of
//! the binding after the write.  Why the view gives the copy's values where none of these
//! happens: the binding's own reads see its own writes either way, the place ends holding the
//! binding's value either way (the write-back copies it home, or copies the view onto itself),
//! and no other route reads what differs between them.  `LOFT_NO_WRITE_BACK_VIEW=1` keeps every
//! copy.
use super::{ViewCause, ViewWalk, record_cause};
use crate::data::{Data, Value};
use crate::fxhash::FxHashSet as HashSet;

/// A plain bind written through, whose copy waits for its write-back.
pub(super) struct PendingBack {
    container: u16,
    /// The place the bind took, spelled so a write-back into the same place compares equal.
    key: String,
    /// The same with every index read as any: the shape an element read is compared against.
    shape: String,
    /// The variables the place's spelling reads; one assigned while pending ends the proof.
    place_vars: Vec<u16>,
    /// `open.len()` at the bind: the write-back must be a statement of the same block.
    frame: usize,
    loop_level: u8,
    /// The field offsets written through the binding so far; `None` is every field.
    fields: Option<HashSet<i32>>,
    /// The container and every local bound to it whole since (`_vector_1 = v` before a `for`
    /// walks `v`): a read through any of them is a read of the container.
    aliases: Vec<u16>,
    /// Every local bound to one ELEMENT of the container since (a `for` loop's variable, its
    /// value the tail of the block the `Set` walks): its field reads are reads of the container.
    elements: Vec<u16>,
}

/// The place `n` names — `(spelling, shape, variables read)` — for a variable, a vector element
/// (`OpGetVector`, its nullable twin) and a field (`OpGetField`), through a `?` / `!` discharge
/// block's projection.  `None` for any other shape: the proof then never starts, and the bind
/// keeps its copy.
pub(super) fn place_key(n: &Value, data: &Data) -> Option<(String, String, Vec<u16>)> {
    match n.unspan() {
        Value::Var(x) => Some((format!("v{x}"), format!("v{x}"), vec![*x])),
        Value::Call(op, args) => {
            let name = data.def(*op).name();
            if matches!(name, "OpGetVector" | "OpGetVectorNullable") && args.len() == 3 {
                let (k, s, mut vars) = place_key(&args[0], data)?;
                args[2].walk(&mut |x| {
                    if let Value::Var(v) = x {
                        vars.push(*v);
                    }
                });
                Some((
                    format!("{k}[{:?}]", args[2].unspan()),
                    format!("{s}[*]"),
                    vars,
                ))
            } else if name == "OpGetField"
                && let [base, off, ..] = &args[..]
                && let Value::Int(off) = off.unspan()
            {
                let (k, s, vars) = place_key(base, data)?;
                Some((format!("{k}.{off}"), format!("{s}.{off}"), vars))
            } else {
                None
            }
        }
        Value::Block(bl) if matches!(bl.name, "ncc" | "ncr") => {
            bl.operators.iter().find_map(|o| match o.unspan() {
                Value::Set(_, val) => place_key(val, data),
                _ => None,
            })
        }
        _ => None,
    }
}

impl ViewWalk<'_> {
    /// Called where a plain bind written through would take its copy: start the proof instead,
    /// when the place has a spelling.  `false` — take the copy now.
    pub(super) fn start_write_back(&mut self, v: u16, container: u16, rhs: &Value) -> bool {
        if crate::env_once!(std::env::var_os("LOFT_NO_WRITE_BACK_VIEW").is_some()) {
            return false;
        }
        let Some((key, shape, mut place_vars)) = place_key(rhs, self.data) else {
            return false;
        };
        place_vars.push(container);
        self.pending_backs.insert(
            v,
            PendingBack {
                container,
                key,
                shape,
                place_vars,
                frame: self.open.len(),
                loop_level: self.loop_level,
                fields: Some(HashSet::default()),
                aliases: vec![container],
                elements: Vec::new(),
            },
        );
        true
    }

    /// The binding `v` takes its copy: the proof failed, or never finished.
    pub(super) fn condemn_back(&mut self, v: u16, why: &'static str) {
        if let Some(p) = self.pending_backs.remove(&v) {
            crate::rewrite_census::declined_in(
                "R-WriteBack",
                &self.function.name,
                self.function.name(v),
                why,
            );
            if crate::env_once!(std::env::var_os("LOFT_TRACE_DISTURB").is_some()) {
                eprintln!(
                    "[write-back] {} `{}` keeps its copy: {why} at line {}",
                    self.function.name,
                    self.function.name(v),
                    self.line
                );
            }
            let d = self.copy_disturbance(ViewCause::WrittenThrough, p.container);
            record_cause(&mut self.out, v, d);
        }
    }

    /// A rebind of `v` ends its earlier bind: unwritten-back writes are lost under the copy.
    pub(super) fn rebind_back(&mut self, v: u16) {
        self.condemn_back(v, "rebound before its write-back");
        self.written_back.remove(&v);
    }

    /// The block at `open.len()` closes: a binding of it still pending was never written back.
    pub(super) fn close_backs(&mut self) {
        let frame = self.open.len();
        let ended: Vec<u16> = self
            .pending_backs
            .iter()
            .filter(|(_, p)| p.frame >= frame)
            .map(|(v, _)| *v)
            .collect();
        for v in ended {
            self.condemn_back(v, "its block ends before a write-back");
        }
    }

    /// The walk ends: nothing still pending was written back.
    pub(super) fn end_backs(&mut self) {
        let left: Vec<u16> = self.pending_backs.keys().copied().collect();
        for v in left {
            self.condemn_back(v, "never written back");
        }
    }

    /// One statement while bindings are pending, BEFORE the walk's own handling of it: a
    /// write-back ends a proof (and is named to [`ViewWalk::track_write_backs`] as the copy
    /// onto itself it then is), and every other event that can tell the view from the copy
    /// ends one by taking the copy.
    pub(super) fn step_backs(&mut self, stmt: &Value) {
        self.backs_here.clear();
        if self.leading > 0 || (self.pending_backs.is_empty() && self.written_back.is_empty()) {
            return;
        }
        // The write-back itself: `OpCopyRecord(v, <the bind's place>)`, a statement of the
        // bind's own block.
        if let Value::Call(d, args) = stmt.unspan()
            && self.data.def(*d).name() == "OpCopyRecord"
            && let [src, dst, _] = &args[..]
            && let Value::Var(k) = src.unspan()
            && let Some(p) = self.pending_backs.get(k)
            && p.frame == self.open.len()
            && place_key(dst, self.data).is_some_and(|(key, _, _)| key == p.key)
        {
            let k = *k;
            let container = p.container;
            self.pending_backs.remove(&k);
            self.written_back.insert(k, container);
            self.backs_here.insert(k);
        }
        // A write through a binding already written back reaches its place only as a view.
        let gone: Vec<(u16, u16)> = self
            .written_back
            .iter()
            .filter(|(v, _)| {
                !self.backs_here.contains(*v) && self.writes_through(stmt, **v).is_some()
            })
            .map(|(v, c)| (*v, *c))
            .collect();
        for (v, c) in gone {
            self.written_back.remove(&v);
            crate::rewrite_census::declined_in(
                "R-WriteBack",
                &self.function.name,
                self.function.name(v),
                "written through after its write-back",
            );
            let d = self.copy_disturbance(ViewCause::WrittenThrough, c);
            record_cause(&mut self.out, v, d);
        }
        if self.pending_backs.is_empty() {
            return;
        }
        let exits = self.exits(stmt);
        let mut assigned: Vec<u16> = Vec::new();
        stmt.walk(&mut |n| {
            if let Value::Set(x, _) = n {
                assigned.push(*x);
            }
        });
        let mut whole: Vec<(u16, u16)> = Vec::new();
        stmt.walk(&mut |n| {
            if let Value::Set(t, val) = n
                && let Value::Var(a) = val.unspan()
            {
                whole.push((*t, *a));
            }
        });
        for p in self.pending_backs.values_mut() {
            for &(t, a) in &whole {
                if p.aliases.contains(&a) && !p.aliases.contains(&t) {
                    p.aliases.push(t);
                }
            }
        }
        let pending: Vec<u16> = self.pending_backs.keys().copied().collect();
        for v in pending {
            let p = &self.pending_backs[&v];
            let level = p.loop_level;
            let left = exits.returns
                || (exits.loops && !exits.targets.is_empty())
                || exits.targets.iter().any(|&t| t <= i32::from(level));
            if left {
                self.condemn_back(v, "an exit leaves before the write-back");
                continue;
            }
            if p.place_vars.iter().any(|x| assigned.contains(x)) {
                self.condemn_back(v, "a variable of its place is assigned");
                continue;
            }
            // Writes first: a statement that writes a field and reads it by another route is
            // judged as if the write came first, which only ever takes the copy.
            if let Some(w) = self.writes_through(stmt, v) {
                let p = self.pending_backs.get_mut(&v).expect("pending");
                match (w, &mut p.fields) {
                    (Writes::Fields(offs), Some(f)) => f.extend(offs),
                    _ => p.fields = None,
                }
            }
            let p = &self.pending_backs[&v];
            // Nothing written yet: any read sees the same value either way.
            let clash = match (&p.fields, self.container_reads(stmt, v, p)) {
                (Some(f), _) if f.is_empty() => false,
                (_, None) => true,
                (Some(f), Some(r)) => r.iter().any(|o| f.contains(o)),
                (None, Some(r)) => !r.is_empty(),
            };
            if clash {
                self.condemn_back(v, "another route reads its container");
            }
        }
    }

    /// A `Set(target, rhs)` whose value is a block or a branch, before the walk reads its
    /// statements one by one: a tail of `rhs` that projects an element out of a pending
    /// binding's container (or an alias of it) is bound to `target`, so the tail itself reads
    /// no field, and `target` is one of that container's elements from here on.
    pub(super) fn note_tail_binds(&mut self, target: u16, rhs: &Value) {
        if self.pending_backs.is_empty() {
            return;
        }
        let mut tails: Vec<&Value> = Vec::new();
        collect_tails(rhs, &mut tails);
        let projections = self.data.op_sets().projections.clone();
        for tail in tails {
            let Value::Call(op, args) = tail.unspan() else {
                continue;
            };
            if !projections.contains(op) {
                continue;
            }
            let Some(Value::Var(base)) = args.first().map(Value::unspan) else {
                continue;
            };
            let mut hit = false;
            for p in self.pending_backs.values_mut() {
                if p.aliases.contains(base) {
                    hit = true;
                    if !p.elements.contains(&target) {
                        p.elements.push(target);
                    }
                }
            }
            if hit {
                self.tail_binds.insert(std::ptr::from_ref(tail));
            }
        }
    }

    /// Does `stmt` write through `v`?  [`Writes::Fields`] for scalar field sets on `v` itself,
    /// [`Writes::All`] for any other write through it (a nested place, a callee, a growth),
    /// `None` for no write.
    fn writes_through(&self, stmt: &Value, v: u16) -> Option<Writes> {
        let mut offs: HashSet<i32> = HashSet::default();
        let mut direct = 0usize;
        let mut other = false;
        stmt.walk(&mut |n| match n {
            Value::Call(op, args) => {
                let name = self.data.def(*op).name();
                if name.starts_with("OpSet")
                    && let [base, off, ..] = &args[..]
                    && matches!(base.unspan(), Value::Var(x) if *x == v)
                    && let Value::Int(off) = off.unspan()
                {
                    offs.insert(*off);
                    direct += 1;
                    return;
                }
                let mut roots = crate::fxhash::FxHashSet::default();
                if name.starts_with("Op") {
                    if crate::parser::writes_its_first_argument(name)
                        && let Some(a) = args.first()
                    {
                        crate::parser::collect_write_roots(a, self.data, &mut roots);
                    }
                    if matches!(name, "OpCopyRecord" | "OpRemove")
                        && let Some(a) = args.get(1)
                    {
                        crate::parser::collect_write_roots(a, self.data, &mut roots);
                    }
                } else {
                    roots.extend(crate::use_analysis::call_written_roots(
                        n,
                        self.data,
                        &mut crate::fxhash::FxHashMap::default(),
                    ));
                }
                if roots.contains(&v) {
                    other = true;
                }
            }
            Value::CallRef(..)
                if crate::use_analysis::call_written_roots(
                    n,
                    self.data,
                    &mut crate::fxhash::FxHashMap::default(),
                )
                .contains(&v) =>
            {
                other = true;
            }
            _ => {}
        });
        if other {
            Some(Writes::All)
        } else if direct > 0 {
            Some(Writes::Fields(offs))
        } else {
            None
        }
    }

    /// Does `w` name the pending binding's container: one of its aliases, or an open view of
    /// one?
    fn of_container(&self, w: u16, p: &PendingBack) -> bool {
        p.aliases.contains(&w)
            || p.elements.contains(&w)
            || self
                .open
                .iter()
                .flatten()
                .any(|&(view, c, _)| view == w && p.aliases.contains(&c))
    }

    /// Is `base` an element of the pending binding's container of the binding's own shape — a
    /// view of the container of the same record type and depth, or a projection spelled
    /// like the bind's place up to its indices?
    fn element_like(&self, base: &Value, v: u16, p: &PendingBack) -> bool {
        match base.unspan() {
            Value::Var(w) if p.elements.contains(w) => {
                same_record(self.function.tp(*w), self.function.tp(v))
            }
            Value::Var(w) => {
                *w != v
                    && !p.aliases.contains(w)
                    && self.of_container(*w, p)
                    && same_record(self.function.tp(*w), self.function.tp(v))
                    && self.view_depth.get(w) == self.view_depth.get(&v)
            }
            other => place_key(other, self.data).is_some_and(|(_, s, _)| s == p.shape),
        }
    }

    /// The field offsets `stmt` reads off elements of the pending binding's container by a
    /// route other than the binding, or `None` where some mention of the container (or of a
    /// view of it) is no field read: handed on, copied whole, written.  Every mention is
    /// accounted for by node identity — a field read off an element, the container's length,
    /// a projection bound to a variable (its fields are read through that variable) — and one
    /// left over answers `None`.
    fn container_reads(&self, stmt: &Value, v: u16, p: &PendingBack) -> Option<HashSet<i32>> {
        let projections = &self.data.op_sets().projections;
        let mut mentions: HashSet<*const Value> = HashSet::default();
        stmt.walk(&mut |n| {
            if let Value::Var(x) = n
                && *x != v
                && self.of_container(*x, p)
            {
                mentions.insert(std::ptr::from_ref(n));
            }
        });
        if mentions.is_empty() {
            return Some(HashSet::default());
        }
        let mut accounted: HashSet<*const Value> = HashSet::default();
        let mut reads: HashSet<i32> = HashSet::default();
        let account = |n: &Value, acc: &mut HashSet<*const Value>| {
            n.walk(&mut |m| {
                if matches!(m, Value::Var(_)) {
                    acc.insert(std::ptr::from_ref(m));
                }
            });
        };
        stmt.walk(&mut |n| match n {
            Value::Call(op, args) => {
                let name = self.data.def(*op).name();
                if name.starts_with("OpGet")
                    && !projections.contains(op)
                    && let [base, off, ..] = &args[..]
                    && let Value::Int(off) = off.unspan()
                    && self.element_like(base, v, p)
                {
                    reads.insert(*off);
                    account(base, &mut accounted);
                } else if projections.contains(op)
                    && self.tail_binds.contains(&std::ptr::from_ref(n))
                {
                    account(&args[0], &mut accounted);
                } else if matches!(name, "OpLengthVector" | "t_6vector_len")
                    && let [arg] = &args[..]
                    && matches!(arg.unspan(), Value::Var(c) if p.aliases.contains(c))
                {
                    account(arg, &mut accounted);
                }
            }
            Value::Set(x, val) if *x != v => match val.unspan() {
                // A projection bound to a variable: its fields are read through that variable.
                Value::Call(op, args)
                    if projections.contains(op)
                        && args.first().is_some_and(
                            |b| matches!(b.unspan(), Value::Var(c) if p.aliases.contains(c)),
                        ) =>
                {
                    account(&args[0], &mut accounted);
                }
                // A whole alias (`_vector_1 = v`): read through it, it is one of the aliases.
                Value::Var(c) if p.aliases.contains(c) => account(val, &mut accounted),
                _ => {}
            },
            _ => {}
        });
        mentions.is_subset(&accounted).then_some(reads)
    }

    /// The exits in `stmt`: a `return`, whether it holds a loop of its own, and the loop
    /// level each `break` / `continue` targets (`Break(n)` leaves the n-th enclosing loop).
    fn exits(&self, stmt: &Value) -> Exits {
        let mut e = Exits {
            returns: false,
            loops: false,
            targets: Vec::new(),
        };
        let level = i32::from(self.loop_level);
        stmt.walk(&mut |n| match n {
            Value::Return(_) => e.returns = true,
            Value::Loop(_) => e.loops = true,
            Value::Break(k) | Value::Continue(k) => e.targets.push(level - i32::from(*k)),
            _ => {}
        });
        e
    }
}

/// What a statement writes through a pending binding ([`ViewWalk::writes_through`]).
enum Writes {
    /// Scalar field sets on the binding itself, by offset.
    Fields(HashSet<i32>),
    /// Any other write through it: every field.
    All,
}

/// [`ViewWalk::exits`]'s answer.
struct Exits {
    returns: bool,
    loops: bool,
    targets: Vec<i32>,
}

/// The values `n` can end in: itself, a block's last statement, each arm of an `if`, unspanned.
fn collect_tails<'v>(n: &'v Value, out: &mut Vec<&'v Value>) {
    match n.unspan() {
        Value::Block(bl) => {
            if let Some(last) = bl.operators.last() {
                collect_tails(last, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = ops.last() {
                collect_tails(last, out);
            }
        }
        Value::If(_, t, e) => {
            collect_tails(t, out);
            collect_tails(e, out);
        }
        other => out.push(other),
    }
}

/// The same record type, whatever each value's deps: the deps say which stores a value borrows,
/// not which fields it has.
fn same_record(a: &crate::data::Type, b: &crate::data::Type) -> bool {
    use crate::data::Type;
    match (a.base(), b.base()) {
        (Type::Reference(x, _), Type::Reference(y, _)) => x == y,
        (x, y) => x == y,
    }
}
