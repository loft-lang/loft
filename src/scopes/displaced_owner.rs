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

use super::capture_builds::{copied_for_a_build, is_record_local, local_slot, owner_slot_capture};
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
    loops: Vec<(Armed, Armed, usize)>,
    /// The statement lists around the place the walk is at.
    open: Vec<*const Vec<Value>>,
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
    /// The captured locals that end with a block, by the statement list they are declared in.
    end_with: HashMap<*const Vec<Value>, HashSet<u16>>,
}

/// The locals among `of` that are declared in a block of `code`, by its statement list: the
/// innermost one with every mention of the local in it.  One that is mentioned in the body itself
/// lives as long as the frame and is left out.
fn block_locals(code: &Value, of: &HashSet<u16>) -> HashMap<*const Vec<Value>, HashSet<u16>> {
    fn visit(
        n: &Value,
        around: &mut Vec<*const Vec<Value>>,
        of: &HashSet<u16>,
        homes: &mut HashMap<u16, Vec<*const Vec<Value>>>,
    ) {
        if let Value::Set(x, _) | Value::Var(x) = n.unspan()
            && of.contains(x)
        {
            let home = homes.entry(*x).or_insert_with(|| around.clone());
            let shared = home.iter().zip(around.iter()).take_while(|(a, b)| a == b);
            let shared = shared.count();
            home.truncate(shared);
        }
        let list = match n.unspan() {
            Value::Block(b) | Value::Loop(b) => Some(std::ptr::from_ref(&b.operators)),
            _ => None,
        };
        around.extend(list);
        n.for_each_child(&mut |c| visit(c, around, of, homes));
        if list.is_some() {
            around.pop();
        }
    }
    let mut homes = HashMap::default();
    visit(code, &mut Vec::new(), of, &mut homes);
    let mut out: HashMap<*const Vec<Value>, HashSet<u16>> = HashMap::default();
    for (x, home) in homes {
        // (The first list is the body of the function.)
        if home.len() > 1
            && let Some(list) = home.last()
        {
            out.entry(*list).or_default().insert(x);
        }
    }
    out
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
    fn leave(&mut self, out: u16, again: bool, mut armed: Armed) {
        let Some(at) = self.loops.len().checked_sub(1 + usize::from(out)) else {
            return;
        };
        for list in &self.open[self.loops[at].2..] {
            self.end(*list, &mut armed);
        }
        let to = &mut self.loops[at];
        let side = if again { &mut to.1 } else { &mut to.0 };
        *side = join(side.take(), armed);
    }

    /// The locals declared in `list` end: the frame is done with what they name.
    fn end(&self, list: *const Vec<Value>, armed: &mut Armed) {
        if let Some(ended) = self.end_with.get(&list)
            && let Some((some, each)) = armed
        {
            some.retain(|p| !ended.contains(&p.1));
            each.retain(|p| !ended.contains(&p.1));
        }
    }

    fn walk(&mut self, n: &Value, mut armed: Armed) -> Armed {
        armed.as_ref()?;
        match n.unspan() {
            Value::Block(body) => {
                self.open.push(&raw const body.operators);
                for op in &body.operators {
                    armed = self.walk(op, armed);
                }
                self.open.pop();
                self.end(&raw const body.operators, &mut armed);
                armed
            }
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
                    self.loops.push((None, None, self.open.len()));
                    self.open.push(&raw const body.operators);
                    for op in &body.operators {
                        armed = self.walk(op, armed);
                    }
                    self.open.pop();
                    let (out, again, _) = self.loops.pop().unwrap_or_default();
                    self.end(&raw const body.operators, &mut armed);
                    armed = join(armed, again);
                    left = join(left, out);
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
    /// The locals that get another value after a closure read them.
    pub(super) replaced: HashSet<u16>,
    /// The closure may hold what it read after the local is given another value, and another
    /// closure holds it too.
    pub(super) outlived: HashSet<(u16, u16)>,
    /// Every pair that is not one of `named`.
    pub(super) let_go: HashSet<(u16, u16)>,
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
    let mut captured = HashSet::default();
    code.walk(&mut |n| captured.extend(capture_write(n, data, vars).map(|(_, _, x)| x)));
    let mut paths = Paths {
        end_with: block_locals(code, &captured),
        data,
        vars,
        loops: Vec::new(),
        open: Vec::new(),
        found: HashSet::default(),
        rebound: HashSet::default(),
        captured: HashSet::default(),
        hosted,
        together: HashSet::default(),
        unsure: HashSet::default(),
    };
    paths.walk(code, Some((HashSet::default(), HashSet::default())));
    let outlived = (paths.rebound.intersection(&paths.together))
        .copied()
        .collect();
    Displaced {
        outlived,
        let_go: paths.captured.difference(&paths.found).copied().collect(),
        handed_late: (paths.found.intersection(&paths.rebound))
            .filter(|p| !paths.unsure.contains(p))
            .copied()
            .collect(),
        mixed: paths.found.intersection(&paths.rebound).copied().collect(),
        replaced: paths.rebound.iter().map(|p| p.1).collect(),
        named: paths.found,
    }
}

/// The pairs whose owner slot may hold, where the record is displaced, what the local still names:
/// the store went there at the build.
pub(super) fn owned_while_named(data: &Data, vars: &Function, code: &Value) -> HashSet<(u16, u16)> {
    let mut named = displaced_while_named(data, vars, code).named;
    if let Some(read) = vars.capture_builds() {
        named.retain(|p| {
            !read.handed_at_rebind.contains(p) && !read.let_go_when_displaced.contains(p)
        });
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
            // By the slot, whose name in a record of several functions says which one's it is.
            let of = |x: u16| local_slot(data, vars, r, x, "__own") == a;
            let own = i32::from(database.position(kt, &data.attr_name(r, a)));
            if own == at {
                if named.iter().any(|p| p.0 == w && of(p.1)) {
                    early.insert((w, own));
                }
            } else if i32::from(database.position(kt, &read)) == at && of(x) {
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
/// The third set is [`Displaced::let_go`].
pub(super) fn kept_by_the_frame(
    data: &Data,
    vars: &Function,
    code: &Value,
) -> (
    HashSet<(u16, u16)>,
    HashSet<(u16, u16)>,
    HashSet<(u16, u16)>,
) {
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
    (named, late, found.let_go)
}

/// Does record `r` have an owner slot beside its slot for local `c`?  One of the same name may be
/// another function's, where the record holds closures of both (`LOFT_NO_SHARED_OWNER_SLOTS=1`
/// takes any record for one that has it).
fn owns_beside(data: &Data, vars: &Function, r: u32, c: u16) -> bool {
    if crate::keys::shared_owner_slots_off() {
        return true;
    }
    let slot = local_slot(data, vars, r, c, "");
    !vars.taken_at_build(r, c)
        && slot != usize::MAX
        && data.attr(r, &format!("{}__own", data.attr_name(r, slot))) != usize::MAX
}

/// The capture slots that end where a write of the field displaces their closure behind the block of
/// what it captured, by the displaced record's local and the record local, with the type each
/// holds.  A closure that is there when that block ends takes the store over (the frame frees it
/// only where no record was built), so no name is left for it but the slot.  Of a record without an
/// owner slot filled for the capture: that one ends by [`released_with_record`].
pub(super) fn released_behind_the_block(
    data: &Data,
    vars: &Function,
    code: &Value,
) -> HashMap<(u16, u16), Vec<(i32, Type)>> {
    let mut out: HashMap<(u16, u16), Vec<(i32, Type)>> = HashMap::default();
    if crate::keys::displaced_owner_release_off() || crate::keys::block_end_release_off() {
        return out;
    }
    let mut writes: Vec<(u16, i32, u16)> = Vec::new();
    code.walk(&mut |n| writes.extend(capture_write(n, data, vars)));
    // A copy made for the closure is the record's from the build on (`loop_captures`).
    let copied = |x: u16| copied_for_a_build(vars, x);
    writes.retain(|&(_, _, x)| {
        // @FR-O-Proxy asks free — the block's own value, not a view of another one.
        // @FR-O-Override — and not one whose release is another's.
        let owned = vars.tp(x).depend().is_empty() && !vars.is_skip_free(x);
        matches!(vars.tp(x).base(), Type::Reference(..))
            && !vars.is_argument(x)
            && (owned || copied(x))
    });
    if writes.is_empty() {
        return out;
    }
    let mut all: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Set(t, _) = n.unspan()
            && displaces(n, vars).is_some()
        {
            all.insert(*t);
        }
    });
    let mut own_site: HashMap<u16, u16> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Block(b) = n.unspan()
            && b.name == crate::parser::closures::FN_FIELD_REPLACE
        {
            let mut t = None;
            for op in &b.operators {
                op.walk(&mut |n| {
                    if let Value::Set(v, _) = n.unspan()
                        && displaces(n, vars).is_some()
                    {
                        t = Some(*v);
                    }
                    if let Some((w, _, _)) = capture_write(n, data, vars)
                        && let Some(t) = t
                    {
                        own_site.insert(w, t);
                    }
                });
            }
        }
    });
    let mut ends = |w: u16, at: i32, x: u16, t: u16| {
        if record_of(vars, t) == record_of(vars, w) {
            let slots = out.entry((t, w)).or_default();
            if slots.iter().all(|s| s.0 != at) {
                slots.push((at, vars.tp(x).clone()));
            }
        }
    };
    let skipped: HashSet<u16> = (writes.iter().map(|w| w.2))
        .filter(|x| copied(*x))
        .collect();
    let mut named = HashSet::default();
    if !skipped.is_empty() {
        other_names(code, &skipped, data, &mut named);
    }
    for &(w, at, x) in &writes {
        if skipped.contains(&x) && !named.contains(&x) {
            for &t in &all {
                ends(w, at, x, t);
            }
        }
    }
    writes.retain(|w| !skipped.contains(&w.2));
    let captured: HashSet<u16> = writes.iter().map(|w| w.2).collect();
    for (list, locals) in block_locals(code, &captured) {
        let mut inside: HashSet<u16> = HashSet::default();
        let mut outside: HashSet<u16> = HashSet::default();
        binds_of_displaced(code, list, false, vars, &mut inside, &mut outside);
        for &(w, at, x) in writes.iter().filter(|w| locals.contains(&w.2)) {
            let owned = writes.iter().any(|o| o.0 == w && o.2 == x && o.1 != at);
            if owned {
                continue;
            }
            // The site that builds `w` displaces the closure of an earlier pass: what that one
            // read is not what the local names now, or the slot was emptied ahead of this.
            let here = own_site
                .get(&w)
                .filter(|_| data.type_owns_droppable_anywhere(vars.tp(x)));
            for &t in outside.difference(&inside).chain(here) {
                ends(w, at, x, t);
            }
        }
    }
    for slots in out.values_mut() {
        slots.sort_by_key(|s| s.0);
    }
    out
}

/// The locals among `of` whose store has another name in `n`, or a release by their own: all but a
/// local that is filled in place, as a copy is, and given to a closure.
fn other_names(n: &Value, of: &HashSet<u16>, data: &Data, out: &mut HashSet<u16>) {
    let is = |v: &Value| matches!(v.unspan(), Value::Var(x) if of.contains(x));
    match n.unspan() {
        Value::Var(x) if of.contains(x) => {
            out.insert(*x);
        }
        Value::Set(x, rhs) if of.contains(x) => {
            if !matches!(rhs.unspan(), Value::Null) {
                out.insert(*x);
            }
        }
        Value::Call(d, args) => {
            let at = match data.def(*d).name() {
                "OpDatabase" | "OpConvBoolFromRef" => 0,
                "OpCopyRecord" => 1,
                // (A release unless the local names the store: the local is its witness alone.)
                free if free.starts_with("OpFreeRefIf") => 1,
                "OpSetDbRef" => 2,
                _ => usize::MAX,
            };
            for (i, a) in args.iter().enumerate() {
                if i != at || !is(a) {
                    other_names(a, of, data, out);
                }
            }
        }
        other => other.for_each_child(&mut |c| other_names(c, of, data, out)),
    }
}

/// The locals of the displaced records that `n` binds inside the statement list `list` and outside.
fn binds_of_displaced(
    n: &Value,
    list: *const Vec<Value>,
    within: bool,
    vars: &Function,
    inside: &mut HashSet<u16>,
    outside: &mut HashSet<u16>,
) {
    if let Value::Set(t, _) = n.unspan()
        && displaces(n, vars).is_some()
    {
        if within { &mut *inside } else { &mut *outside }.insert(*t);
    }
    let within = within
        || matches!(n.unspan(), Value::Block(b) | Value::Loop(b) if std::ptr::eq(&raw const b.operators, list));
    n.for_each_child(&mut |c| binds_of_displaced(c, list, within, vars, inside, outside));
}

/// `emptied`, with the release of the capture slots `slots` of the displaced record `t` ahead of it.
/// A slot may be empty, where no record was ever built: no hook runs then.
pub(super) fn end_captures(t: u16, slots: &[(i32, Type)], emptied: Value, data: &Data) -> Value {
    if slots.is_empty() {
        return emptied;
    }
    let mut out = Vec::new();
    for (at, held) in slots {
        let slot = Value::Call(
            data.def_nr("OpGetDbRef"),
            vec![Value::Var(t), Value::Int(*at)],
        );
        let hooks = data.release_cascade_nr(held);
        if hooks != u32::MAX {
            out.push(v_if(
                Value::Call(data.def_nr("OpConvBoolFromRef"), vec![slot.clone()]),
                Value::Call(hooks, vec![slot.clone()]),
                Value::Null,
            ));
        }
        out.push(Value::Call(data.def_nr("OpFreeRef"), vec![slot]));
    }
    out.push(emptied);
    Value::Insert(out)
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
