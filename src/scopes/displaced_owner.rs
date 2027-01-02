// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#3736, `@FR-L-CapOwn` — what a closure this frame wrote into a struct's field owns goes
//! with it when the frame writes the field again.
//!
//! `for i in 0..3 { h.f = fn() { p.n + i }; p = P { n: i }; }`: the record of the closure holds
//! the store of `p` that it read, and once `p` names another one its owner slot (`p__own`) is the
//! only name left.  The next write of the field displaces the record, so the store ends there.
//!
//! An owner slot is filled at two points: where the local is given another value, which is after
//! the frame is done with the store, and at the build, from the local's witness.  The second is
//! early where the field is written again with the local still naming the store
//! ([`displaced_while_named`]).  There the witness keeps the store and the frame releases it, so
//! an owner slot of a displaced record never holds what the frame still reads.  Where the local
//! is given another value on some paths only, each closure gets a copy of its own where no
//! program can tell (`loop_captures`), and keeps the store for good where one could.
//!
//! Of a captured struct only: a list goes to its closure by `pass_handover`.
//!
//! `LOFT_NO_DISPLACED_OWNER_RELEASE=1` leaves the store behind.

use super::capture_builds::{is_record_local, local_slot, owner_slot_capture};
use crate::data::{Data, Type, Value, v_if};
use crate::database::Stores;
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// The record type of local `w`.
fn record_of(vars: &Function, w: u16) -> Option<u32> {
    match vars.tp(w).base() {
        Type::Reference(r, _) => Some(*r),
        _ => None,
    }
}

/// The record local, the slot and the local of a capture's write: `OpSetDbRef(w, slot, x)`.
fn capture_write(n: &Value, data: &Data, vars: &Function) -> Option<(u16, i32, u16)> {
    let Value::Call(d, args) = n.unspan() else {
        return None;
    };
    let [w, slot, x] = args.as_slice() else {
        return None;
    };
    match (w.unspan(), slot.unspan(), x.unspan()) {
        (Value::Var(w), Value::Int(slot), Value::Var(x))
            if data.def(*d).name() == "OpSetDbRef" && is_record_local(vars, *w) =>
        {
            Some((*w, *slot, *x))
        }
        _ => None,
    }
}

/// Is `n` the bind of a record that a write of its field displaces (`___oldrec_N = …`)?
fn displaces(n: &Value, vars: &Function) -> Option<u32> {
    match n.unspan() {
        Value::Set(t, rhs)
            if !matches!(rhs.unspan(), Value::Null)
                && vars.name(*t).trim_start_matches('_').starts_with("oldrec") =>
        {
            record_of(vars, *t)
        }
        _ => None,
    }
}

/// The captures whose closure the frame may displace with the local still naming what it read.
/// A walk along the paths of the body: a build arms its captures, another value for the local
/// disarms them, and a displaced record of the same type finds the ones still armed.  `None` is
/// a path that does not go on.
struct Paths<'a> {
    data: &'a Data,
    vars: &'a Function,
    /// What is armed where each loop around is left, and where it goes round again.
    loops: Vec<(Armed, Armed)>,
    found: HashSet<(u16, u16)>,
    /// The pairs whose local is given another value while the closure may still be there.
    rebound: HashSet<(u16, u16)>,
    /// Every capture of a struct by a closure.
    captured: HashSet<(u16, u16)>,
    /// The record locals built in a struct's field.
    hosted: HashSet<u16>,
    /// The pairs where the closures of two such records hold one value at once.
    together: HashSet<(u16, u16)>,
    /// The rebound pairs whose local is given another value where no closure may have been made.
    unsure: HashSet<(u16, u16)>,
}

/// The `(record local, captured local)` pairs armed on a path: on some way there, and on each.
type Armed = Option<(HashSet<(u16, u16)>, HashSet<(u16, u16)>)>;

fn join(a: Armed, b: Armed) -> Armed {
    match (a, b) {
        (Some((mut some, mut each)), Some((other, all))) => {
            some.extend(other);
            each.retain(|p| all.contains(p));
            Some((some, each))
        }
        (a, b) => a.or(b),
    }
}

impl Paths<'_> {
    fn leave(&mut self, out: u16, again: bool, armed: Armed) {
        let Some(at) = self.loops.len().checked_sub(1 + usize::from(out)) else {
            return;
        };
        let to = &mut self.loops[at];
        let side = if again { &mut to.1 } else { &mut to.0 };
        *side = join(side.take(), armed);
    }

    fn walk(&mut self, n: &Value, mut armed: Armed) -> Armed {
        armed.as_ref()?;
        match n.unspan() {
            Value::If(test, then, other) => {
                let armed = self.walk(test, armed);
                let a = self.walk(then, armed.clone());
                let b = self.walk(other, armed);
                join(a, b)
            }
            Value::Loop(body) => {
                // A second pass starts with what the first one armed; a third adds nothing.
                let mut left = None;
                for _ in 0..2 {
                    self.loops.push((None, None));
                    for op in &body.operators {
                        armed = self.walk(op, armed);
                    }
                    let (out, again) = self.loops.pop().unwrap_or_default();
                    left = join(left, out);
                    armed = join(armed, again);
                }
                left
            }
            Value::Break(out) => {
                self.leave(*out, false, armed);
                None
            }
            Value::Continue(out) => {
                self.leave(*out, true, armed);
                None
            }
            Value::Return(v) => {
                self.walk(v, armed);
                None
            }
            Value::Set(x, rhs) => {
                let displaced = displaces(n, self.vars);
                let mut armed = self.walk(rhs, armed);
                if let Some((armed, each)) = &mut armed {
                    for pair in armed.iter().filter(|a| a.1 == *x) {
                        self.rebound.insert(*pair);
                        if !each.contains(pair) {
                            self.unsure.insert(*pair);
                        }
                    }
                    armed.retain(|&(_, c)| c != *x);
                    each.retain(|&(_, c)| c != *x);
                    if let Some(r) = displaced {
                        let gone = |w: u16| record_of(self.vars, w) == Some(r);
                        self.found.extend(armed.iter().filter(|a| gone(a.0)));
                        armed.retain(|a| !gone(a.0));
                        each.retain(|a| !gone(a.0));
                    }
                }
                armed
            }
            other => {
                if let Some((w, _, x)) = capture_write(n, self.data, self.vars)
                    && matches!(self.vars.tp(x).base(), Type::Reference(..))
                    && let Some((armed, each)) = &mut armed
                {
                    let mut twins = armed
                        .iter()
                        .filter(|a| a.1 == x && a.0 != w && self.hosted.contains(&a.0))
                        .peekable();
                    if self.hosted.contains(&w) && twins.peek().is_some() {
                        self.together.extend(twins);
                        self.together.insert((w, x));
                    }
                    self.captured.insert((w, x));
                    armed.insert((w, x));
                    each.insert((w, x));
                }
                other.for_each_child(&mut |c| armed = self.walk(c, armed.take()));
                armed
            }
        }
    }
}

/// Pairs of a record local and a local its closure captured.
#[derive(Default)]
pub(super) struct Displaced {
    /// A write of the field may displace the closure while the local names what it read.
    pub(super) named: HashSet<(u16, u16)>,
    /// Those among them whose local may also be given another value first, on another path.
    pub(super) mixed: HashSet<(u16, u16)>,
    /// The closure may hold what it read after the local is given another value, and another
    /// closure holds it too; or the field is one that several closures are written into, whose
    /// record has no owner slots.
    pub(super) outlived: HashSet<(u16, u16)>,
    /// The `mixed` pairs whose closure is there wherever the local is given another value.
    pub(super) handed_late: HashSet<(u16, u16)>,
}

impl Displaced {
    /// Is it a fact of the run alone whether the record in `w` or the local `x` ends what the
    /// closure read: it may be displaced with `x` still naming that, or after another value for
    /// `x`, where the closure may not have been made?  Without an owner slot for it the record
    /// takes the value at the build on every path.
    pub(super) fn unsettled(&self, data: &Data, vars: &Function, w: u16, x: u16) -> bool {
        self.mixed.contains(&(w, x))
            && !self.handed_late.contains(&(w, x))
            && record_of(vars, w).is_some_and(|r| owns_beside(data, vars, r, x))
    }
}

/// What a write of a field finds of the closures `code` puts there.
pub(super) fn displaced_while_named(data: &Data, vars: &Function, code: &Value) -> Displaced {
    if crate::keys::displaced_owner_release_off()
        || !(0..vars.count()).any(|w| is_record_local(vars, w))
    {
        return Displaced::default();
    }
    let mut hosted = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Set(w, rhs) = n.unspan()
            && let Value::Call(d, _) = rhs.unspan()
            && data.def(*d).name() == "OpChildRec"
        {
            hosted.insert(*w);
        }
    });
    let mut paths = Paths {
        data,
        vars,
        loops: Vec::new(),
        found: HashSet::default(),
        rebound: HashSet::default(),
        captured: HashSet::default(),
        hosted,
        together: HashSet::default(),
        unsure: HashSet::default(),
    };
    paths.walk(code, Some((HashSet::default(), HashSet::default())));
    // A record of several closures says nothing of what it owns, so they all own theirs or none does.
    let united =
        |p: &&(u16, u16)| record_of(vars, p.0).is_some_and(|r| data.def(r).is_union_record());
    // (A value the local keeps stays the frame's, and they all borrow it.)
    let left: HashSet<u16> = paths.rebound.iter().filter(united).map(|p| p.1).collect();
    let mut outlived: HashSet<(u16, u16)> = (paths.captured.iter())
        .filter(|p| united(p) && left.contains(&p.1))
        .copied()
        .collect();
    outlived.extend(paths.rebound.intersection(&paths.together));
    Displaced {
        outlived,
        handed_late: (paths.found.intersection(&paths.rebound))
            .filter(|p| !paths.unsure.contains(p))
            .copied()
            .collect(),
        mixed: paths.found.intersection(&paths.rebound).copied().collect(),
        named: paths.found,
    }
}

/// The pairs whose owner slot may hold, where the record is displaced, what the local still names:
/// the store went there at the build.
pub(super) fn owned_while_named(data: &Data, vars: &Function, code: &Value) -> HashSet<(u16, u16)> {
    let mut named = displaced_while_named(data, vars, code).named;
    if let Some(read) = vars.capture_builds() {
        named.retain(|p| !read.handed_at_rebind.contains(p));
    }
    named
}

/// The owner slots of each record local this frame builds, by offset with the type each holds,
/// that hold nothing the frame still names when the record is displaced: every build that fills
/// one from a witness is followed by another value for the local.
pub(super) fn released_with_record(
    data: &Data,
    vars: &Function,
    code: &Value,
    database: &Stores,
) -> HashMap<u16, Vec<(i32, Type)>> {
    let mut out: HashMap<u16, Vec<(i32, Type)>> = HashMap::default();
    if crate::keys::displaced_owner_release_off() {
        return out;
    }
    let named = owned_while_named(data, vars, code);
    let mut early: HashSet<(u16, i32)> = HashSet::default();
    code.walk(&mut |n| {
        let Some((w, at, x)) = capture_write(n, data, vars) else {
            return;
        };
        let Some(r) = record_of(vars, w) else { return };
        let kt = data.def(r).known_type();
        for a in 0..data.attributes(r) {
            let Some(read) = owner_slot_capture(data, r, a) else {
                continue;
            };
            let own = i32::from(database.position(kt, &data.attr_name(r, a)));
            if own == at {
                let still = |p: &&(u16, u16)| p.0 == w && vars.name(p.1) == read;
                if named.iter().any(|p| still(&p)) {
                    early.insert((w, own));
                }
            } else if i32::from(database.position(kt, &read)) == at && vars.name(x) == read {
                let slots = out.entry(w).or_default();
                if slots.iter().all(|s| s.0 != own) {
                    slots.push((own, data.attr_type(r, a).clone()));
                }
            }
        }
    });
    for (w, slots) in &mut out {
        slots.retain(|s| !early.contains(&(*w, s.0)));
    }
    out.retain(|_, slots| !slots.is_empty());
    out
}

/// The `(record local, captured local)` pairs whose store stays with the frame at the build: the
/// struct stays in the frame, and a write of its field may displace the closure with the local
/// still naming the store.  Where the local may also be given another value first, the witness
/// hands the store to the closure there ([`super::Scopes::hand_over_at_rebind`]).  A record that
/// closures of several functions share may have no owner slot for it: its store goes at the build.
pub(super) fn kept_by_the_frame(
    data: &Data,
    vars: &Function,
    code: &Value,
) -> (HashSet<(u16, u16)>, HashSet<(u16, u16)>) {
    let found = displaced_while_named(data, vars, code);
    let mut named = found.named;
    named.retain(|p| {
        !found.mixed.contains(p)
            || found.handed_late.contains(p)
                && record_of(vars, p.0).is_some_and(|r| owns_beside(data, vars, r, p.1))
    });
    if !named.is_empty() {
        let leaves: HashSet<u16> = super::capture_adoption::field_host_builds(data, vars, code)
            .into_iter()
            .filter(|b| b.leaves)
            .map(|b| b.record_local)
            .collect();
        named.retain(|(w, _)| !leaves.contains(w));
    }
    let late = (named.intersection(&found.handed_late).copied()).collect();
    (named, late)
}

/// Does record `r` have an owner slot beside its slot for local `c`?  One of the same name may be
/// another function's, where the record holds closures of both (`LOFT_NO_OWNER_SLOT_BESIDE=1`
/// takes any record for one that has it).
fn owns_beside(data: &Data, vars: &Function, r: u32, c: u16) -> bool {
    if crate::keys::owner_slot_beside_off() {
        return true;
    }
    let slot = local_slot(data, vars, r, c, "");
    slot != usize::MAX && data.attr(r, &format!("{}__own", data.attr_name(r, slot))) != usize::MAX
}

/// `emptied`, with the release of the owner slots `slots` of the displaced record `t` ahead of it.
pub(super) fn end_slots(t: u16, slots: &[(i32, Type)], emptied: Value, data: &Data) -> Value {
    if slots.is_empty() {
        return emptied;
    }
    let mut out = Vec::new();
    for (at, held) in slots {
        let slot = Value::Call(
            data.def_nr("OpGetDbRef"),
            vec![Value::Var(t), Value::Int(*at)],
        );
        let free = Value::Call(data.def_nr("OpFreeRef"), vec![slot.clone()]);
        let hooks = data.release_cascade_nr(held);
        let end = if hooks == u32::MAX {
            free
        } else {
            Value::Insert(vec![Value::Call(hooks, vec![slot.clone()]), free])
        };
        out.push(v_if(
            Value::Call(data.def_nr("OpConvBoolFromRef"), vec![slot]),
            end,
            Value::Null,
        ));
    }
    out.push(emptied);
    Value::Insert(out)
}

impl super::Scopes<'_> {
    /// `@FR-L-CapOwn` — what goes ahead of `c = …` for a store that stayed with the frame at the
    /// build: each closure that reads it takes it over, now that the local lets go of it.
    pub(super) fn hand_over_at_rebind(
        &self,
        function: &Function,
        data: &Data,
        c: u16,
    ) -> Vec<Value> {
        let kept = &self.capture_build_backing.named_when_displaced;
        if kept.is_empty() {
            return Vec::new();
        }
        let Some(&witness) = self.owner_witness.get(&c) else {
            return Vec::new();
        };
        let mut records: Vec<u16> = (kept.iter().filter(|p| p.1 == c).map(|p| p.0)).collect();
        records.sort_unstable();
        let mut out = Vec::new();
        for w in records {
            if !self
                .capture_build_backing
                .handed_at_rebind
                .contains(&(w, c))
            {
                continue;
            }
            let Some(own) = self.record_slot_pos(function, data, w, c, "__own") else {
                continue;
            };
            out.push(own_slot_gets(w, own, Value::Var(witness), data));
            out.push(crate::data::v_set(
                witness,
                Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
            ));
        }
        out
    }
}

/// `w.<capture>__own = held`.
pub(super) fn own_slot_gets(w: u16, own: u16, held: Value, data: &Data) -> Value {
    Value::Call(
        data.def_nr("OpSetDbRef"),
        vec![Value::Var(w), Value::Int(i32::from(own)), held],
    )
}
